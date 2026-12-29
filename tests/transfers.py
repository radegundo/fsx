"""Run: python3 -B tests/transfers.py /absolute/path/to/fsx (Linux)."""
import fcntl
import os
from pathlib import Path
import pty
import re
import resource
import select
import signal
import subprocess
import tempfile
import termios
import time
import unittest

from terminal_safety import BINARY, screen_rows


class Transfers(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        home = self.home = Path(temp.name).resolve()
        self.cwd = home / "src"
        self.cwd.mkdir()
        self.a = self.cwd / "a"
        self.a.write_bytes(b"original")
        self.z = self.cwd / "z"
        self.z.mkdir()

    def start(self, rows=24, cols=120, limit=None):
        master, slave = self.master, self.slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        self.initial = termios.tcgetattr(slave)
        termios.tcsetwinsize(slave, (rows, cols))

        def setup():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
            if limit:
                signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
                resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))

        env = dict(PATH=os.defpath, HOME=str(self.home), LANG="C.UTF-8",
                   TERM="xterm-256color")
        for key in ("DATA", "CACHE", "CONFIG", "STATE"):
            env[f"XDG_{key}_HOME"] = str(self.home / key)
        self.proc = subprocess.Popen([BINARY], stdin=slave, stdout=slave, stderr=slave,
                                     cwd=self.cwd, env=env, preexec_fn=setup)
        self.addCleanup(self.cleanup_process)
        self.output = bytearray()
        self.wait_for("FSX")

    def cleanup_process(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()

    def pump(self):
        if select.select([self.master], [], [], 0.015)[0]:
            self.output.extend(os.read(self.master, 65536))

    def screen(self):
        return "\n".join(s.rstrip() for _, s in sorted(screen_rows(self.output).items()))

    def wait_for(self, needle, timeout=4):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.pump()
            if needle in self.screen():
                return
            if self.proc.poll() is not None:
                break
        self.fail(f"missing {needle!r}:\n{self.screen()}")

    def send(self, keys, expect=None):
        self.assertEqual(os.write(self.master, keys), len(keys))
        if expect:
            self.wait_for(expect)

    def finish(self, keys=b"q"):
        if keys:
            self.send(keys)
        deadline = time.monotonic() + 4
        while self.proc.poll() is None and time.monotonic() < deadline:
            self.pump()
        self.assertEqual(self.proc.poll(), 0, self.screen())
        self.assertEqual(termios.tcgetattr(self.slave), self.initial)

    def test_control_legacy(self):
        self.start()
        self.send(b"yjlp", "Copied 1/1")
        self.finish()
        self.assertEqual((self.z / "a").read_bytes(), b"original")
        self.assertEqual(self.a.read_bytes(), b"original")

    def test_review_copy(self):
        self.start()
        self.send(b"yjlP", "y run")
        screen = self.screen()
        for field in ("Transfer review", str(self.cwd), str(self.z), "8 bytes"):
            self.assertIn(field, screen)
        self.assertEqual(list(self.z.iterdir()), [])
        self.send(b"y", "Copied 1/1")
        self.send(b"J", "Transfer history")
        self.wait_for("Copied 1/1")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual((self.z / "a").read_bytes(), b"original")
        self.assertNotEqual(self.a.stat().st_ino, (self.z / "a").stat().st_ino)


    def test_move_skip_and_keep_both(self):
        (self.cwd / "b").write_bytes(b"second")
        (self.z / "a").write_bytes(b"first target")
        (self.z / "b").mkdir()
        (self.z / "b" / "old").write_bytes(b"tree")
        (self.z / "b-copy").symlink_to("missing")
        self.start()
        self.send(b"  xlP", "CONFLICT")
        self.send(b"s", 'SKIP "a"')
        self.send(b"b", "y run")
        self.assertIn('"b" -> "b-copy-2"', self.screen())
        self.send(b"y", "Moved 1/1 | 1 skipped")
        self.send(b"J", "Transfer history")
        self.wait_for("6/6 bytes")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertFalse((self.cwd / "b").exists())
        self.assertEqual((self.z / "a").read_bytes(), b"first target")
        self.assertEqual((self.z / "b/old").read_bytes(), b"tree")
        self.assertEqual(os.readlink(self.z / "b-copy"), "missing")
        self.assertEqual((self.z / "b-copy-2").read_bytes(), b"second")
        self.assertEqual(len(list(self.z.iterdir())), 4)

    def test_reserved_names(self):
        (self.cwd / "a-copy").write_bytes(b"also staged")
        (self.z / "a").write_bytes(b"old")
        self.start()
        self.send(b"  ylP", "CONFLICT")
        self.send(b"b", "y run")
        self.assertIn("a-copy-2", self.screen())
        self.send(b"y", "Copied 2/2")
        self.finish()
        self.assertEqual((self.z / "a-copy-2").read_bytes(), b"original")
        self.assertEqual((self.z / "a-copy").read_bytes(), b"also staged")
        self.assertEqual((self.z / "a").read_bytes(), b"old")
        self.assertEqual(self.a.read_bytes(), b"original")

    def test_keep_both_directory_no_merge(self):
        tree = self.cwd / "b"
        tree.mkdir()
        (tree / ".raw").write_bytes(b"\x00tree")
        (self.z / "b").mkdir()
        (self.z / "b/old").write_bytes(b"stay")
        self.start()
        self.send(b"jyjlP", "CONFLICT")
        self.send(b"b", "y run")
        self.send(b"y", "Copied 1/1")
        self.finish()
        self.assertEqual((tree / ".raw").read_bytes(), b"\x00tree")
        self.assertEqual((self.z / "b-copy/.raw").read_bytes(), b"\x00tree")
        self.assertEqual(list((self.z / "b").iterdir()), [self.z / "b/old"])
        self.assertEqual((self.z / "b/old").read_bytes(), b"stay")

    def test_cancel_conflict_and_reopen(self):
        (self.z / "a").write_bytes(b"old")
        self.start()
        self.send(b"xjlP", "CONFLICT")
        self.send(b"\x1b", "Cancelled before transfer")
        self.send(b"P", "CONFLICT")
        self.send(b"y", "Cancelled before transfer")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual((self.z / "a").read_bytes(), b"old")

    def test_duplicate_preserves_cut(self):
        (self.cwd / "b.txt").write_bytes(b"two")
        self.start()
        self.send(b"xjC", "y run")
        self.assertIn("b-copy.txt", self.screen())
        self.send(b"y", "Duplicated 1/1")
        self.send(b"\x1b[F" + b"lP", "y run")
        self.assertIn("Move | 1 item", self.screen())
        self.send(b"y", "Moved 1/1")
        self.send(b"J", "Transfer history")
        self.wait_for("Duplicated 1/1")
        self.finish()
        self.assertFalse(self.a.exists())
        self.assertEqual((self.z / "a").read_bytes(), b"original")
        self.assertEqual((self.cwd / "b.txt").read_bytes(), b"two")
        self.assertEqual((self.cwd / "b-copy.txt").read_bytes(), b"two")

    def test_duplicate_native_and_escaped(self):
        name = os.fsdecode(b"a\xff\x1b[2J.txt")
        self.a.rename(self.cwd / name)
        self.start()
        self.send(b"C", "y run")
        self.assertIn(r"a\xff\x1b[2J-copy.txt", self.screen())
        self.send(b"y", "Duplicated 1/1")
        self.finish()
        for path in (name, name.replace(".txt", "-copy.txt")):
            self.assertEqual((self.cwd / path).read_bytes(), b"original")

    def test_duplicate_tree(self):
        (self.z / "d").mkdir()
        (self.z / "d/.hidden").write_bytes(b"payload")
        self.start(cols=80)
        self.send(b"jC", "y run")
        self.send(b"y", "Duplicated 1/1")
        self.finish()
        for name in ("z", "z-copy"):
            self.assertEqual((self.cwd / name / "d/.hidden").read_bytes(), b"payload")

    def test_queued_confirmation_while_scanning(self):
        self.start()
        self.send(b"Cy", "y run")
        self.send(b"\x1b", "Cancelled before transfer")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertFalse((self.cwd / "a-copy").exists())

    def test_duplicate_alias(self):
        os.link(self.a, self.cwd / "b")
        self.start()
        self.send(b"C", "y run")
        self.send(b"y", "Duplicated 1/1")
        self.finish()
        self.assertEqual(self.a.stat().st_nlink, 2)
        self.assertTrue(self.a.samefile(self.cwd / "b"))
        self.assertFalse(self.a.samefile(self.cwd / "a-copy"))
        self.assertEqual((self.cwd / "a-copy").read_bytes(), b"original")

    def test_move_alias_nested_refused_before_any_rename(self):
        tree = self.cwd / "b"
        tree.mkdir()
        os.link(self.a, tree / "alias")
        self.start()
        self.send(b"  xlP")
        self.wait_for("hard-link aliases")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertTrue(self.a.samefile(tree / "alias"))
        self.assertEqual(list(self.z.iterdir()), [])

    def test_move_alias_batch_refused_before_any_rename(self):
        (self.cwd / "b").write_bytes(b"alias")
        os.link(self.cwd / "b", self.cwd / "c")
        self.start()
        self.send(b"   xlP", "hard-link aliases")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual((self.cwd / "b").read_bytes(), b"alias")
        self.assertTrue((self.cwd / "b").samefile(self.cwd / "c"))
        self.assertEqual(list(self.z.iterdir()), [])

    def test_copy_alias_batch_independent(self):
        os.link(self.a, self.cwd / "b")
        self.start()
        self.send(b"  ylP", "y run")
        self.send(b"y", "Copied 2/2")
        self.finish()
        self.assertTrue(self.a.samefile(self.cwd / "b"))
        copies = [self.a, self.z / "a", self.z / "b"]
        self.assertEqual(len({p.stat().st_ino for p in copies}), 3)
        for p in copies:
            self.assertEqual(p.read_bytes(), b"original")

    def test_destination_alias_skip(self):
        os.link(self.a, self.z / "a")
        self.start()
        self.send(b"xjlP", "CONFLICT")
        self.send(b"s", "y run")
        self.send(b"y", "Moved 0/0 | 1 skipped")
        self.finish()
        self.assertTrue(self.a.samefile(self.z / "a"))
        self.assertEqual(self.a.read_bytes(), b"original")

    def test_stale_second_prevents_first_move(self):
        b = self.cwd / "b"
        b.write_bytes(b"two")
        self.start()
        self.send(b"  xlP", "y run")
        b.rename(self.cwd / "old")
        b.write_bytes(b"new")
        self.send(b"y", "source changed")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual(b.read_bytes(), b"new")
        self.assertEqual((self.cwd / "old").read_bytes(), b"two")
        self.assertEqual(list(self.z.iterdir()), [])

    def test_stale_nested(self):
        child = self.z / "child"
        child.write_bytes(b"was")
        self.start()
        self.send(b"jC", "y run")
        child.write_bytes(b"now")
        self.send(b"y", "source changed")
        self.finish()
        self.assertEqual(child.read_bytes(), b"now")
        self.assertFalse((self.cwd / "z-copy").exists())

    def test_change_during_conflict_review_invalidates_batch(self):
        # Skipping the edited row must not revive an outdated review.
        b = self.cwd / "b"
        b.write_bytes(b"old")
        (self.z / "b").write_bytes(b"keep")
        self.start()
        self.send(b"  xlP", "CONFLICT")
        b.write_bytes(b"new")
        self.send(b"s", "y run")
        self.send(b"y", "source changed")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual(b.read_bytes(), b"new")
        self.assertEqual(list(self.z.iterdir()), [self.z / "b"])
        self.assertEqual((self.z / "b").read_bytes(), b"keep")

    def test_rapid_nested_alias_write(self):
        child = self.z / "child"
        child.write_bytes(b"was")
        alias = self.home / "alias"
        os.link(child, alias)
        self.start()
        self.send(b"j", "child")
        child.write_bytes(b"was")
        self.send(b"C", "y run")
        alias.write_bytes(b"now")
        self.send(b"y", "source changed")
        self.finish()
        self.assertTrue(alias.samefile(child))
        self.assertEqual(child.read_bytes(), b"now")
        self.assertFalse((self.cwd / "z-copy").exists())

    def test_stale_source_parent(self):
        self.start()
        self.send(b"yjlP", "y run")
        old = self.cwd.rename(self.home / "old")
        self.cwd.mkdir()
        self.a.write_bytes(b"other")
        self.send(b"y", "directory changed")
        self.finish()
        self.assertEqual((old / "a").read_bytes(), b"original")
        self.assertEqual(self.a.read_bytes(), b"other")
        self.assertEqual(list((old / "z").iterdir()), [])

    def test_stale_target_parent(self):
        self.start()
        self.send(b"xjlP", "y run")
        old = self.z.rename(self.cwd / "old")
        self.z.mkdir()
        self.send(b"y", "directory changed")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual(list(self.z.iterdir()), [])
        self.assertEqual(list(old.iterdir()), [])

    def test_late_collision_no_renumber(self):
        self.start()
        self.send(b"C", "y run")
        (self.cwd / "a-copy").write_bytes(b"late")
        self.send(b"y", "target appeared")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual((self.cwd / "a-copy").read_bytes(), b"late")
        self.assertFalse((self.cwd / "a-copy-2").exists())

    def test_special_nested_move(self):
        os.mkfifo(self.z / "fifo")
        self.start()
        self.send(b"jxhP", "special file refused")
        self.finish()
        self.assertTrue((self.z / "fifo").is_fifo())
        self.assertFalse((self.home / "z").exists())

    def test_nested_link_duplicate(self):
        (self.z / "link").symlink_to(self.a)
        self.start()
        self.send(b"jC", "link or special file refused")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertTrue((self.z / "link").is_symlink())
        self.assertFalse((self.cwd / "z-copy").exists())

    def test_link_destination_parent(self):
        (self.cwd / "b").symlink_to(self.z)
        self.start()
        self.send(b"yjlP", "Transfer stopped")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual(list(self.z.iterdir()), [])

    def test_depth_cap(self):
        deep = self.z.joinpath(*(["d"] * 65))
        deep.mkdir(parents=True)
        self.start()
        self.send(b"jC", "Transfer stopped")
        self.send(b"J", "Transfer history")
        self.wait_for("depth 64")
        self.finish()
        self.assertTrue(deep.is_dir())
        self.assertFalse((self.cwd / "z-copy").exists())

    def test_stale_before_plan(self):
        self.start()
        self.send(b"y", "Copy 1")
        self.a.write_bytes(b"changed")
        self.send(b"jlP", "entry changed")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"changed")
        self.assertEqual(list(self.z.iterdir()), [])

    def test_same_folder(self):
        self.start()
        self.send(b"xP", "same folder")
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual(len(list(self.cwd.iterdir())), 2)

    def test_descendant(self):
        (self.z / "inner").mkdir()
        self.start()
        self.send(b"jyllP", "destination inside source")
        self.finish()
        self.assertEqual(list((self.z / "inner").iterdir()), [])

    def test_resize_drops_confirmation(self):
        self.start()
        self.send(b"xjlP", "y run")
        termios.tcsetwinsize(self.slave, (22, 100))
        self.wait_for("Cancelled before transfer")
        self.finish(b"yq")
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual(list(self.z.iterdir()), [])

    def test_paste_drops_confirmation(self):
        self.start()
        self.send(b"C", "y run")
        self.send(b"\x1b[200~y\x1b[201~", "Cancelled before transfer")
        self.finish(b"yq")
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertFalse((self.cwd / "a-copy").exists())

    def test_hidden_targets_not_confirmable(self):
        path = self.a.rename(self.cwd / ("لا" * 18 + "ALFA"))
        self.start(rows=10, cols=48)
        self.send(b"jxklP", "Blocked: targets do not fit")
        self.assertNotIn("y run", self.screen())
        self.send(b"y", "Cancelled before transfer")
        self.finish()
        self.assertEqual(path.read_bytes(), b"original")
        self.assertEqual(list(self.z.iterdir()), [])

    def test_modal_owns_keys(self):
        self.start()
        self.send(b"J", "No transfers this session")
        self.send(b"CafooyxPpD\x1b", "FSX")
        self.finish()
        self.assertEqual(len(list(self.cwd.iterdir())), 2)
        self.assertEqual(self.a.read_bytes(), b"original")

    def test_partial_error_log(self):
        data = b"xyz" * 4096
        (self.cwd / "b").write_bytes(data)
        (self.cwd / "c").write_bytes(b"later")
        self.start(limit=4096)
        self.send(b"   ylP", "y run")
        self.send(b"y", "Copied 1/3")
        self.send(b"J", "Transfer history")
        self.wait_for("File too large")
        self.assertIn("4104/12301 bytes", self.screen())
        self.assertIn("check partial output", self.screen())
        self.send(b"\x1b", "FSX")
        self.send(b"P", "CONFLICT")
        self.assertIn("Copy | 2 items", self.screen())
        self.assertIn('CONFLICT "b"', self.screen())
        self.assertNotIn('"a" -> "a"', self.screen())
        self.finish()
        self.assertEqual(self.a.read_bytes(), b"original")
        self.assertEqual((self.z / "a").read_bytes(), b"original")
        self.assertEqual((self.cwd / "b").read_bytes(), data)
        self.assertEqual((self.z / "b").read_bytes(), data[:4096])
        self.assertEqual((self.cwd / "c").read_bytes(), b"later")
        self.assertFalse((self.z / "c").exists())

    def interrupt_copy(self, key):
        size = 512 * 1024 * 1024
        with self.a.open("r+b") as f:
            f.seek(size - 4)
            f.write(b"tail")
        self.start()
        self.send(b"yjlP", "y run")
        self.send(b"y", "Copying")
        output = self.z / "a"
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            if output.exists() and output.stat().st_size:
                break
            self.pump()
        self.assertGreater(output.stat().st_size, 0)
        if key == b"\x1b":
            until = time.monotonic() + 4
            while time.monotonic() < until:
                self.pump()
                live = re.search(rf"0/1 items [|] ([1-9][0-9]*)/{size} bytes", self.screen())
                if live:
                    break
            self.assertIsNotNone(live, self.screen())
            self.assertLess(int(live.group(1)), size)
            self.send(key, "Cancelled")
            self.send(b"J", "Transfer history")
            self.wait_for("check partial output")
            self.finish()
        elif key:
            self.finish(key)
        else:
            self.proc.send_signal(signal.SIGTERM)
            self.finish(None)
        length = output.stat().st_size
        self.assertTrue(0 < length < size, length)
        if key == b"\x1b":
            self.assertIn(f"{length}/{size} bytes", self.screen())
            print(f"Esc: live={live.group(1)}, retained={length}, source={size}", flush=True)
        time.sleep(0.06)
        self.assertEqual(output.stat().st_size, length)
        self.assertEqual(self.a.stat().st_size, size)
        with self.a.open("rb") as f:
            self.assertEqual(f.read(8), b"original")
            f.seek(-4, 2)
            self.assertEqual(f.read(), b"tail")
        with output.open("rb") as f:
            self.assertEqual(f.read(8), b"original")

    def test_cancel_in_progress(self):
        self.interrupt_copy(b"\x1b")

    def test_quit_in_progress(self):
        self.interrupt_copy(b"q")

    def test_ctrl_c_in_progress(self):
        self.interrupt_copy(b"\x03")

    def test_signal_in_progress(self):
        self.interrupt_copy(None)


if __name__ == "__main__":
    unittest.main(verbosity=2)
