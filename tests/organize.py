"""Organize regression tests: python3 -B tests/organize.py /absolute/path/to/fsx."""
import fcntl
import os
from pathlib import Path
import pty
import select
import signal
import struct
import tempfile
import termios
import time
import unittest

from terminal_safety import BINARY, screen_rows


class Organize(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.cwd = self.base / "fixture"
        self.cwd.mkdir()
        self.outside = self.base / "outside"
        self.outside.write_bytes(b"untouched")

    def tearDown(self):
        self.assertEqual(self.outside.read_bytes(), b"untouched")

    def files(self, *names):
        for name in names:
            (self.cwd / name).write_bytes(os.fsencode(name))

    def contents(self, **expected):
        self.assertEqual({p.name: p.read_bytes() for p in self.cwd.iterdir()}, expected)

    def start(self, rows=24, cols=110):
        self.master, self.slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        self.initial = termios.tcgetattr(self.slave)
        self.resize(rows, cols)
        self.pid = os.fork()
        if not self.pid:
            try:
                os.close(self.master)
                os.setsid()
                fcntl.ioctl(self.slave, termios.TIOCSCTTY, 0)
                for fd in range(3):
                    os.dup2(self.slave, fd)
                os.close(self.slave)
                os.chdir(self.cwd)
                os.execve(BINARY, [str(BINARY)], {
                    "PATH": str(self.base / "no-helpers"), "TERM": "xterm-256color", "LANG": "C.UTF-8",
                    "HOME": str(self.base), "TMPDIR": str(self.base),
                    **{"XDG_" + var: str(self.base / var) for var in
                       ("DATA_HOME", "CONFIG_HOME", "CACHE_HOME", "STATE_HOME")},
                })
            finally:
                os._exit(127)
        self.addCleanup(self.stop)
        self.output = bytearray()
        self.expect("FSX")

    def resize(self, rows, cols):
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def send(self, keys):
        data = keys.encode() if isinstance(keys, str) else keys
        self.assertEqual(os.write(self.master, data), len(data))

    def read(self):
        if select.select([self.master], [], [], 0.02)[0]:
            self.output.extend(os.read(self.master, 65536))

    def expect(self, text):
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            self.read()
            frame = "\n".join(screen_rows(self.output).values())
            if text in frame:
                return frame
        self.fail(f"timeout waiting for {text!r}, last screen:\n{frame}")

    def stop(self):
        self.send(b"\x03")
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            self.read()
            pid, code = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.assertEqual(code, 0)
                self.assertEqual(termios.tcgetattr(self.slave), self.initial)
                return
        os.kill(self.pid, signal.SIGKILL)
        os.waitpid(self.pid, 0)
        self.fail("FSX did not exit")

    def test_select_filtered(self):
        self.files("a.txt", "b.txt", ".hidden.txt", "other")
        self.start()
        self.send("/txt\r*")
        self.expect("2 marked")
        self.send("i")
        self.expect("0 marked")
        self.contents(**{k: k.encode() for k in ("a.txt", "b.txt", ".hidden.txt", "other")})

    def test_control_space(self):
        self.files("a")
        self.start()
        self.send(" ")
        self.expect("1 marked")
        self.contents(a=b"a")

    def test_batch_and_undo(self):
        self.files("x.txt", "y.txt")
        self.start()
        self.send("*M")
        self.expect("Batch rename")
        self.send("pre-\t-end\tx\tX\t03\r")
        frame = self.expect("y confirm")
        self.assertIn('"x.txt" -> "pre-X-end001.txt"', frame)
        self.assertIn('"y.txt" -> "pre-y-end002.txt"', frame)
        self.contents(**{"x.txt": b"x.txt", "y.txt": b"y.txt"})
        self.send("y")
        self.expect("Renamed 2/2")
        self.contents(**{"pre-X-end001.txt": b"x.txt", "pre-y-end002.txt": b"y.txt"})
        self.send("U")
        frame = self.expect("y confirm")
        self.assertIn('"pre-X-end001.txt" -> "x.txt"', frame)
        self.send("y")
        self.expect("Undone 2/2")
        self.contents(**{"x.txt": b"x.txt", "y.txt": b"y.txt"})
        self.send("U")
        self.expect("Nothing to undo")

    def preview(self, keys="*Mnew-\r"):
        self.send(keys)
        return self.expect("y confirm")

    def confirm(self, count=2, verb="Renamed"):
        self.send("y")
        self.expect(f"{verb} {count}/{count}")

    def test_glob_filtered_inverse(self):
        names = ("abc.txt", "aé.txt", "a*.txt", "a1.txt", ".a1.txt", "a1.bin")
        self.files(*names)
        self.start()
        self.send("/txt\rma?.txt\r")
        self.expect("3 marked - 3 matched")
        self.send("i")
        self.expect("1 marked")
        self.send("ma\\*.txt\r")
        self.expect("2 marked - 1 matched")
        self.preview("Mnew-\r")
        self.confirm()
        self.contents(**{("new-" if k in ("abc.txt", "a*.txt") else "") + k:
                         k.encode() for k in names})

    def test_range_backwards_and_cancel(self):
        self.files("a", "b", "c", "d", ".x")
        self.start()
        self.send("jvj\x1b")
        self.expect("Cancelled")
        self.send("jvkkv")
        self.expect("3 marked")
        self.preview("Mnew-\r")
        self.confirm(3)
        self.contents(**{"new-b": b"b", "new-c": b"c", "new-d": b"d",
                         "a": b"a", ".x": b".x"})

    def test_sort_number_and_hidden(self):
        self.files(".env", "a.tar.gz", "b.")
        self.start()
        self.preview(".s*M\t\t\t\t2\r")
        self.confirm(3)
        self.contents(**{"a.tar01.gz": b"a.tar.gz", ".env02": b".env", "b03.": b"b."})

    def test_directory_and_symlink(self):
        (self.cwd / "a.d").mkdir()
        (self.cwd / "a.d" / "kid").write_bytes(b"kid")
        (self.cwd / "link.s").symlink_to(self.outside)
        self.start()
        self.preview("*M\t-b\r")
        self.confirm()
        self.assertEqual((self.cwd / "a.d-b" / "kid").read_bytes(), b"kid")
        self.assertEqual((self.cwd / "link-b.s").readlink(), self.outside)
        self.preview("U")
        self.confirm(2, "Undone")
        self.assertEqual(sorted(p.name for p in self.cwd.iterdir()), ["a.d", "link.s"])
        self.assertEqual((self.cwd / "link.s").readlink(), self.outside)
        self.assertEqual((self.cwd / "a.d" / "kid").read_bytes(), b"kid")

    def test_hard_link_undo(self):
        self.files("a")
        for alias in ("b", ".other"):
            (self.cwd / alias).hardlink_to(self.cwd / "a")
        inode = (self.cwd / "a").stat().st_ino
        self.start()
        self.preview()
        self.confirm()
        self.contents(**{"new-a": b"a", "new-b": b"a", ".other": b"a"})
        self.assertEqual({p.stat().st_ino for p in self.cwd.iterdir()}, {inode})
        self.preview("U")
        self.confirm(2, "Undone")
        self.contents(**{"a": b"a", "b": b"a", ".other": b"a"})
        self.assertEqual({p.stat().st_ino for p in self.cwd.iterdir()}, {inode})

    def test_hard_link_edited_after_preview(self):
        self.files("a", "b")
        alias = self.cwd / ".alias"
        alias.hardlink_to(self.cwd / "b")
        self.start()
        self.preview()
        alias.write_bytes(b"X")
        self.send("y")
        self.expect("entry changed")
        self.contents(**{"a": b"a", "b": b"X", ".alias": b"X"})

    def test_skip_unchanged_and_undo(self):
        self.files("aa.aa", "b")
        self.start()
        frame = self.preview("*M\t\ta\t$\r")
        self.assertIn('"b" -> "b" (skip)', frame)
        self.confirm(1)
        self.contents(**{"$$.aa": b"aa.aa", "b": b"b"})
        frame = self.preview("U")
        self.assertNotIn('"b" ->', frame)
        self.confirm(1, "Undone")
        self.contents(**{"aa.aa": b"aa.aa", "b": b"b"})

    def test_escape_enter_and_uppercase_cancel(self):
        self.files("a", "b")
        self.start()
        for cancel in ("\x1b", "\r", "Y", "e", "\x1by"):
            self.preview()
            self.send(cancel)
            self.expect("Cancelled")
            self.contents(a=b"a", b=b"b")
        self.send("U")
        self.expect("Nothing to undo")

    def test_resize_confirmation(self):
        self.files("a", "b")
        self.start()
        self.preview()
        self.resize(12, 72)
        self.expect("Cancelled")
        self.send("y")
        self.expect("Copy 2")
        self.contents(a=b"a", b=b"b")

    def test_resize_queued_y(self):
        self.files("a", "b")
        self.start()
        self.preview()
        os.kill(self.pid, signal.SIGSTOP)
        try:
            deadline = time.monotonic() + 4
            while time.monotonic() < deadline:
                pid, code = os.waitpid(self.pid, os.WUNTRACED | os.WNOHANG)
                if pid and os.WIFSTOPPED(code):
                    break
                time.sleep(0.01)
            else:
                self.fail("FSX did not stop for queued-key test")
            self.send("y")
            self.resize(10, 28)
        finally:
            os.kill(self.pid, signal.SIGCONT)
        self.send("U")
        self.expect("Nothing to undo")
        self.contents(a=b"a", b=b"b")

    def test_paste_confirm_and_edit(self):
        self.files("a", "b")
        self.start()
        for keys in ("*M", "*Mnew-\r"):
            self.send(keys)
            self.expect("y confirm" if keys.endswith("\r") else "Batch rename")
            self.send("\x1b[200~abc\ry\x1b[201~")
            self.expect("Cancelled")
            self.send("y")
            self.expect("Copy 2")
            self.contents(a=b"a", b=b"b")

    def test_undo_resize_paste_cancel_retry(self):
        self.files("a")
        self.start()
        self.preview("Mnew-\r")
        self.confirm(1)
        self.preview("U")
        self.resize(15, 70)
        self.expect("Cancelled")
        self.preview("U")
        self.send("\x1b[200~y\x1b[201~")
        self.expect("Cancelled")
        self.contents(**{"new-a": b"a"})
        self.preview("U")
        self.confirm(1, "Undone")
        self.contents(a=b"a")

    def test_visible_pages_and_early_confirm(self):
        names = list("abcdefghi")
        self.files(*names)
        self.start(6, 28)
        self.send("*M-\r")
        frame = self.expect("n next")
        self.assertNotIn("y confirm", frame)
        self.send("y")
        self.expect("Cancelled")
        self.contents(**{k: k.encode() for k in names})
        self.send("*M-\r")
        for index, name in enumerate(names):
            if index and index % 4 == 0:
                self.send("n")
            self.expect(f'"{name}" -> "-{name}"')
        self.expect("y confirm")
        self.confirm(9)
        self.contents(**{"-"+k: k.encode() for k in names})
        self.send("U")
        self.expect("Undo 1-4/9")
        self.send("y")
        self.expect("Cancelled")
        self.contents(**{"-"+k: k.encode() for k in names})

    def test_clipped_lam_alef(self):
        names = ["\u0644\u0627" * 18 + s for s in ("ALFA", "ZETA")]
        self.files(*names)
        self.start(10, 28)
        self.send("*M-\r")
        frame = self.expect("widen for full names")
        self.assertNotIn("y confirm", frame)
        self.send("y")
        self.expect("Copy 2")
        self.contents(**{k: k.encode() for k in names})

    def test_escape_disambiguates_unicode_and_quotes(self):
        names = ["é", r"\u{e9}", 'x" -> "z', "e\u0301", "\u202eabc", "x\u200dy"]
        self.files(*names)
        self.start()
        frame = self.preview()
        for label in [r"\u{e9}", r"\\u{e9}", r'x\" -> \"z', r"e\u{301}", r"\u{202e}abc", r"x\u{200d}y"]:
            self.assertIn(f'"{label}" -> "new-{label}"', frame)
        self.confirm(len(names))
        self.contents(**{"new-"+k: k.encode() for k in names})

    def test_invalid_native_bytes_or_control(self):
        names = ["aa", "bb\x1b[2J", os.fsdecode(b"cc\xff")]
        self.files(*names)
        self.start()
        for keys in ("*M-\r", "/cc\r*M-\r"):
            self.send(keys)
            self.expect("unsupported source name")
            self.send("y")
            self.expect("Copy ")
        self.contents(**{k: os.fsencode(k) for k in names})

    def test_invalid_destinations(self):
        self.files("a", "aa")
        self.start()
        for args, reason in [
                ("../", "invalid destination"), ("\t\ta", "invalid destination"),
                ("\t\ta\t.", "invalid destination"), ("\t\ta\t..", "invalid destination"),
                ("\t\t\t\tx", "number width"), ("\t\t\tb", "enter text to find"),
                ("", "no names would change"), ("p"*255, "invalid destination")]:
            self.send("*M"+args+"\r")
            self.expect(reason)
            self.send("U")
            self.expect("Nothing to undo")
            self.contents(a=b"a", aa=b"aa")
        self.assertFalse((self.base / "a").exists())

    def test_duplicate_proposal(self):
        self.files("a", "ax")
        self.start()
        self.send("*Mpre-\t\tx\r")
        self.expect("duplicate destination")
        self.contents(a=b"a", ax=b"ax")

    def test_collision_including_dangling_link(self):
        self.files("a", "b")
        link = self.cwd / "new-b"
        link.symlink_to("missing")
        self.start()
        self.send("  Mnew-\r")
        self.expect("occupied")
        self.assertEqual(link.readlink(), Path("missing"))
        self.assertFalse((self.cwd / "new-a").exists())
        self.assertEqual((self.cwd / "a").read_bytes(), b"a")
        self.assertEqual((self.cwd / "b").read_bytes(), b"b")

    def test_collision_after_preview(self):
        self.files("a", "b")
        self.start()
        self.preview()
        self.files("new-b")
        self.send("y")
        self.expect("occupied")
        self.contents(**{"a": b"a", "b": b"b", "new-b": b"new-b"})

    def test_source_replaced_before_preview(self):
        self.files("a", "b")
        self.start()
        (self.cwd / "b").rename(self.base / "held")
        self.files("b")
        self.send("*Mnew-\r")
        self.expect("entry changed")
        self.contents(a=b"a", b=b"b")
        self.assertEqual((self.base / "held").read_bytes(), b"b")

    def test_parent_replaced_after_preview(self):
        self.files("a", "b")
        self.start()
        self.preview()
        held = self.cwd.rename(self.base / "held")
        self.cwd.mkdir()
        self.files("a", "b")
        self.send("y")
        self.expect("changed directory")
        self.contents(a=b"a", b=b"b")
        self.assertEqual({p.name: p.read_bytes() for p in held.iterdir()}, {"a": b"a", "b": b"b"})

    def test_parent_replaced_before_undo_after_refresh(self):
        self.files("a")
        self.start()
        self.preview()
        self.confirm(1)
        held = self.cwd.rename(self.base / "held")
        self.cwd.mkdir()
        self.files("new-a")
        self.send("rU")
        self.expect("changed directory")
        self.contents(**{"new-a": b"new-a"})
        self.assertEqual((held / "new-a").read_bytes(), b"a")

    def test_undo_occupied_original_after_review(self):
        self.files("a", "b")
        self.start()
        self.preview()
        self.confirm()
        self.preview("U")
        (self.cwd / "b").write_bytes(b"other")
        self.send("y")
        self.expect("occupied")
        self.contents(**{"new-a": b"a", "new-b": b"b", "b": b"other"})
        (self.cwd / "b").rename(self.base / "held")
        self.preview("U")
        self.confirm(2, "Undone")
        self.contents(a=b"a", b=b"b")
        self.assertEqual((self.base / "held").read_bytes(), b"other")

    def test_undo_replaced_after_review(self):
        self.files("a", "b")
        self.start()
        self.preview()
        self.confirm()
        self.preview("U")
        (self.cwd / "new-b").rename(self.base / "held")
        self.files("new-b")
        self.send("y")
        self.expect("entry changed")
        self.contents(**{"new-a": b"a", "new-b": b"new-b"})
        self.assertEqual((self.base / "held").read_bytes(), b"b")

    def test_undo_edited_before_review(self):
        self.files("a", "b")
        self.start()
        self.preview()
        self.confirm()
        (self.cwd / "new-b").write_bytes(b"z")
        self.send("rU")
        self.expect("entry changed")
        self.contents(**{"new-a": b"a", "new-b": b"z"})

    def test_undo_filtered_and_cancelled_new_batch(self):
        self.files("a", "b")
        self.start()
        self.preview()
        self.confirm()
        self.send("/new-b\rU")
        self.expect("targets not visible")
        self.preview("Mtry-\r")
        self.send("\x1b")
        self.expect("Cancelled")
        self.preview("/\rU")
        self.confirm(2, "Undone")
        self.contents(a=b"a", b=b"b")

    def test_batch_cap(self):
        names = [str(n) for n in range(257)]
        self.files(*names)
        self.start()
        self.send("*Mnew-\r")
        self.expect("mark at most 256")
        self.contents(**{k: k.encode() for k in names})

    def test_long_form_remains_modal(self):
        self.files("a")
        self.start(8, 40)
        for key in ("M", "m"):
            self.send(key + "x"*256 + "afresh\r")
            try:
                self.expect("Too long")
            finally:
                self.contents(a=b"a")
            self.send("\x1b")
            self.expect("Cancelled")
            self.contents(a=b"a")

    def test_last_page_too_wide(self):
        names = ["a", "b", "c", "d", "z"*11]
        self.files(*names)
        self.start(6, 28)
        self.send("*M-\r")
        self.expect("widen for full names")
        self.send("y")
        self.expect("Copy 5")
        self.contents(**{k: k.encode() for k in names})

    def test_one_cell_boundary(self):
        name = "a"*9
        self.files(name)
        self.start(6, 28)
        frame = self.preview("M--\r")
        self.assertIn(f'"{name}" -> "--{name}"', frame)
        self.confirm(1)
        self.contents(**{"--"+name: name.encode()})

    def test_undo_clip_and_retry(self):
        name = "a"*10
        self.files(name)
        self.start()
        self.preview()
        self.confirm(1)
        self.output.clear()
        self.resize(6, 28)
        self.expect("Name")
        self.send("U")
        self.expect("widen for full names")
        self.contents(**{"new-"+name: name.encode()})
        self.resize(24, 110)
        self.expect("Parent")
        self.preview("U")
        self.confirm(1, "Undone")
        self.contents(**{name: name.encode()})

    def test_original_clipboard_cannot_retarget(self):
        self.files("a")
        target = self.cwd / "out"
        target.mkdir()
        self.start()
        self.preview("yMnew-\r")
        self.confirm(1)
        self.files("a")
        self.send("rjlp")
        self.expect("entry changed")
        self.assertEqual(list(target.iterdir()), [])
        self.assertEqual((self.cwd / "a").read_bytes(), b"a")
        self.assertEqual((self.cwd / "new-a").read_bytes(), b"a")


if __name__ == "__main__":
    unittest.main(verbosity=2)
