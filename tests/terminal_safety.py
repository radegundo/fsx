"""Linux terminal regression tests. Run after cargo build, passing the binary path."""

import fcntl
import os
from pathlib import Path
import pty
import re
import select
import signal
import struct
import sys
import tempfile
import termios
import time
import unittest

BINARY = Path(sys.argv.pop(1) if len(sys.argv) > 1 else 'target/debug/fsx').resolve(strict=True)


def screen_rows(output):
    """Replay Ratatui's cursor-addressed diffs for ASCII status assertions."""
    row = col = 0
    lines = {}
    for part in re.split(r'(\x1b\[[0-9;?]*[a-zA-Z])', output.decode(errors='replace')):
        if part.startswith('\x1b['):
            if part.endswith('H'):
                row, col = (int(n) - 1 for n in part[2:-1].split(';'))
            elif part.endswith('2J'):
                lines.clear()
        elif part:
            old = lines.get(row, '').ljust(col)
            lines[row] = old[:col] + part + old[col + len(part):]
            col += len(part)
    return lines


class TerminalSafety(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.folder = self.base / 'folder'
        self.folder.mkdir()
        self.note = self.folder / 'note'
        self.note.write_bytes(b'keep me')
        self.other = self.base / 'outside'
        self.other.write_bytes(b'different contents')

    def drive(self, keys, rows=24, cols=100, env=None):
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        initial = termios.tcgetattr(slave)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
        child = os.fork()
        if not child:
            try:
                os.close(master)
                os.setsid()
                fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
                for fd in (0, 1, 2):
                    os.dup2(slave, fd)
                os.close(slave)
                os.chdir(self.folder)
                os.execve(BINARY, [str(BINARY)], {
                    'PATH': os.defpath, 'TERM': 'xterm-256color', 'LANG': 'C.UTF-8',
                    'HOME': str(self.base), 'XDG_DATA_HOME': str(self.base / 'share'),
                    **(env or {}),
                })
            finally:
                os._exit(127)
        status = None
        output = bytearray()
        sent = False
        deadline = time.monotonic() + 5
        try:
            while time.monotonic() < deadline:
                if select.select([master], [], [], 0.02)[0]:
                    output.extend(os.read(master, 16384))
                if not sent and not termios.tcgetattr(slave)[3] & termios.ICANON and output:
                    # A queued Escape followed by a letter may decode as Alt+letter.
                    for chunk in (keys if isinstance(keys, tuple) else (keys,)):
                        if callable(chunk):
                            time.sleep(0.12)
                            chunk(slave)
                            time.sleep(0.08)
                            continue
                        os.write(master, chunk)
                        if chunk.endswith(b'\x1b'):
                            time.sleep(0.12)
                    sent = True
                pid, code = os.waitpid(child, os.WNOHANG)
                if pid:
                    status = os.waitstatus_to_exitcode(code)
                    break
        finally:
            if status is None:
                os.kill(child, signal.SIGKILL)
                os.waitpid(child, 0)
        self.assertTrue(sent, 'file manager did not start')
        self.assertEqual(status, 0, 'file manager timed out or crashed')
        self.assertEqual(termios.tcgetattr(slave), initial, 'terminal not restored')

        while select.select([master], [], [], 0)[0]:
            output.extend(os.read(master, 16384))
        return bytes(output)

    def test_create_preserves_existing_file(self):
        self.drive(b'anote\rq')
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_create_does_not_follow_symlink(self):
        (self.folder / 'link').symlink_to(self.other)
        self.drive(b'alink\rq')
        self.assertTrue((self.folder / 'link').is_symlink())
        self.assertEqual(self.other.read_bytes(), b'different contents')

    def test_create_rejects_parent_path(self):
        self.drive(b'a../escape\rq')
        self.assertFalse((self.base / 'escape').exists())

    def test_create_rejects_absolute_path(self):
        path = self.base / 'escape'
        self.drive(b'a' + os.fsencode(path) + b'\rq')
        self.assertFalse(path.exists())

    def test_blank_prompt_returns_to_manager(self):
        self.drive(b'a\rafresh\rq')
        self.assertTrue((self.folder / 'fresh').is_file())

    def test_create_allows_editing(self):
        self.drive(b'afresx\x7fh\rq')
        self.assertTrue((self.folder / 'fresh').is_file())

    def test_delete_is_not_confirmed_by_enter(self):
        self.drive(b'D\rq')
        self.assertTrue(self.note.exists(), 'default delete removed the file')
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_delete_cancel(self):
        self.drive((b'D\x1b', b'q'))
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_create_in_empty_folder(self):
        self.note.unlink()
        self.drive(b'jkl afresh\rq')
        self.assertTrue((self.folder / 'fresh').is_file())

    def test_hidden_working_directory(self):
        self.folder = self.folder.rename(self.base / '.hidden')
        self.drive(b'afresh\rq')
        self.assertTrue((self.folder / 'fresh').is_file())

    def test_create_after_entering_empty_subfolder(self):
        folder = self.folder / 'aaa'
        folder.mkdir()
        self.drive(b'ljafresh\rhq')
        self.assertTrue((folder / 'fresh').is_file())

    @unittest.skipUnless(Path('/usr/bin/gio').exists(), 'requires GIO trash')
    def test_explicit_trash_is_recoverable(self):
        self.drive(b'Dy\rq')
        self.assertFalse(self.note.exists())
        trashed = self.base / 'share/Trash/files/note'
        self.assertTrue(trashed.is_file())
        self.assertEqual(trashed.read_bytes(), b'keep me')

    def test_arrows_and_enter(self):
        folder = self.folder / 'zzz'
        folder.mkdir()
        self.drive(b'\x1b[B\rafresh\rq')
        self.assertTrue((folder / 'fresh').is_file())

    def test_tiny_window_cannot_confirm_invisible_trash(self):
        self.drive(b'Dyq', rows=3, cols=12)
        self.assertTrue(self.note.is_file(), 'an invisible prompt accepted confirmation')

    def test_tiny_window_cannot_create_invisibly(self):
        self.drive(b'anew\rq', rows=3, cols=12)
        self.assertFalse((self.folder / 'new').exists())

    @unittest.skipUnless(Path('/usr/bin/gio').exists(), 'requires GIO trash')
    def test_trash_link_keeps_target(self):
        link = self.folder / 'aaa'
        link.symlink_to(self.other)
        self.drive(b'Dyq')
        self.assertFalse(link.is_symlink())
        self.assertEqual(self.other.read_bytes(), b'different contents')
        self.assertTrue((self.base / 'share/Trash/files/aaa').is_symlink())

    def test_create_fresh_file(self):
        self.drive(b'afresh\rq')
        self.assertEqual((self.folder / 'fresh').read_bytes(), b'')

    def test_new_folder_then_rename(self):
        self.drive(b'Awork\rRdocs\rlafile\rq')
        self.assertTrue((self.folder / 'docs/file').is_file())
        self.assertFalse((self.folder / 'work').exists())

    def test_rename_link(self):
        link = self.folder / 'aaa'
        link.symlink_to(self.other)
        self.drive(b'Rmoved\rq')
        self.assertTrue((self.folder / 'moved').is_symlink())
        self.assertFalse(link.is_symlink())
        self.assertEqual(self.other.read_bytes(), b'different contents')

    def test_rename_conflicts(self):
        target = self.folder / 'z'
        target.symlink_to('absent')
        self.drive(b'Rz\rR../outside\rA..\rAnote\rq')
        self.assertTrue(target.is_symlink())
        self.assertEqual(self.note.read_bytes(), b'keep me')
        self.assertEqual(self.other.read_bytes(), b'different contents')

    def test_cancel_names(self):
        self.drive((b'Rlost\x1b', b'Anew\x1b', b'q'))
        self.assertEqual(list(self.folder.iterdir()), [self.note])

    def test_native_rename(self):
        bad = self.folder / os.fsdecode(b'b\xff')
        bad.write_bytes(b'bad')
        similar = self.folder / 'b�'
        similar.write_bytes(b'good')
        output = self.drive(b'jRfixed\rq')
        self.assertIn(b'b\\xff', output)
        self.assertEqual((self.folder / 'fixed').read_bytes(), b'bad')
        self.assertEqual(similar.read_bytes(), b'good')

    def test_stale_rename(self):
        def replace(_):
            self.note.rename(self.base / 'saved')
            self.note.write_bytes(b'replacement')
        self.drive((b'Rnew', replace, b'\rq'))
        self.assertEqual(self.note.read_bytes(), b'replacement')
        self.assertFalse((self.folder / 'new').exists())

    def test_replaced_directory(self):
        def replace(_):
            self.folder.rename(self.base / 'saved')
            self.folder.mkdir()
        self.drive((b'awrong', replace, b'\rq'))
        self.assertFalse((self.folder / 'wrong').exists())


    def test_copy_tree_and_file(self):
        tree = self.folder / 'aa'
        nested = tree / 'deep'
        nested.mkdir(parents=True)
        (nested / '.hidden').write_bytes(b'\x00data')
        (tree / 'loop').symlink_to('.')
        (tree / 'broken').symlink_to('../gone')
        dest = self.folder / 'zz'
        dest.mkdir()
        self.drive(b'  ylpq')
        self.assertEqual((dest / 'aa/deep/.hidden').read_bytes(), b'\x00data')
        self.assertEqual(os.readlink(dest / 'aa/loop'), '.')
        self.assertEqual(os.readlink(dest / 'aa/broken'), '../gone')
        self.assertEqual((dest / 'note').read_bytes(), self.note.read_bytes())

    def test_cut_multiple(self):
        tree = self.folder / 'aa'
        tree.mkdir()
        (tree / 'f').write_bytes(b'tree')
        dest = self.folder / 'zz'
        dest.mkdir()
        self.drive(b'  xlppq')
        self.assertFalse(tree.exists())
        self.assertFalse(self.note.exists())
        self.assertEqual((dest / 'aa/f').read_bytes(), b'tree')
        self.assertEqual((dest / 'note').read_bytes(), b'keep me')

    def test_cut_partial_collision(self):
        first = self.folder / 'a'
        first.write_bytes(b'one')
        dest = self.folder / 'zz'
        dest.mkdir()
        (dest / 'note').symlink_to(self.other)
        output = self.drive(b'  xlpq')
        self.assertIn(b'1/2', output)
        self.assertEqual((dest / 'a').read_bytes(), b'one')
        self.assertFalse(first.exists())
        self.assertTrue((dest / 'note').is_symlink())
        self.assertEqual(self.note.read_bytes(), b'keep me')
        self.assertEqual(self.other.read_bytes(), b'different contents')

    def test_copy_no_merge_or_overwrite(self):
        dest = self.folder / 'zz'
        dest.mkdir()
        (dest / 'note').write_bytes(b'original')
        (dest / 'a').mkdir()
        (self.folder / 'a').mkdir()
        (self.folder / 'a/new').touch()
        self.drive(b'  ylpq')
        self.assertFalse((dest / 'a/new').exists())
        self.drive(b'jyjlpq')
        self.assertEqual((dest / 'note').read_bytes(), b'original')

    def test_copy_descendant_alias_and_self(self):
        src = self.folder / 'a'
        (src / 'inner').mkdir(parents=True)
        (self.folder / 'z').symlink_to(src / 'inner')
        output = self.drive(b'ypjjlpq')
        self.assertIn('destination inside source', screen_rows(output)[22])
        self.assertEqual(list((src / 'inner').iterdir()), [])

    def test_copy_special(self):
        dest = self.folder / 'zz'
        dest.mkdir()
        os.mkfifo(self.folder / 'a')
        output = self.drive(b'yklpq')
        self.assertIn('cannot copy special file', screen_rows(output)[22])
        self.assertFalse((dest / 'a').exists())

    def test_cut_stale(self):
        dest = self.folder / 'zz'
        dest.mkdir()
        def replace(_):
            self.note.rename(self.base / 'saved')
            self.note.write_bytes(b'replacement')
        self.drive((b'xjl', replace, b'pq'))
        self.assertEqual(self.note.read_bytes(), b'replacement')
        self.assertFalse((dest / 'note').exists())

    def test_copy_raw_link(self):
        link = self.folder / os.fsdecode(b'a\xfe')
        link.symlink_to(self.other)
        dest = self.folder / 'zz'
        dest.mkdir()
        self.drive(b'yklpq')
        self.assertTrue((dest / link.name).is_symlink())
        self.assertEqual((dest / link.name).readlink(), self.other)

    def test_cut_cancel(self):
        dest = self.folder / 'zz'
        dest.mkdir()
        self.drive(b'xujlpq')
        self.assertEqual(self.note.read_bytes(), b'keep me')
        self.assertEqual(list(dest.iterdir()), [])


    def test_trash_clipped_name(self):
        item = self.note.rename(self.folder / ('x' * 75))
        self.drive(b'Dyq', cols=42)
        self.assertEqual(item.read_bytes(), b'keep me')

    def test_trash_too_many_rows(self):
        for i in range(8):
            (self.folder / str(i)).touch()
        self.drive(b'         Dyq', rows=7)
        self.assertEqual(len(list(self.folder.iterdir())), 9)

    def test_trash_resize_cancels(self):
        def resize(fd):
            fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', 18, 60, 0, 0))
        self.drive((b'D', resize, b'yq'))
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_trash_stale(self):
        def replace(_):
            self.note.rename(self.base / 'saved')
            self.note.write_bytes(b'changed')
        self.drive((b'D', replace, b'yq'))
        self.assertEqual(self.note.read_bytes(), b'changed')

    def test_trash_no_gio(self):
        output = self.drive(b'Dyq', env={'PATH': str(self.base)})
        self.assertIn('cannot run gio', screen_rows(output)[22])
        self.assertEqual(self.note.read_bytes(), b'keep me')

    @unittest.skipUnless(Path('/usr/bin/gio').exists(), 'requires GIO trash')
    def test_trash_multiple_after_cancel(self):
        (self.folder / 'two, three').write_text('2')
        self.drive(b'  D\rDyq')
        self.assertEqual(list(self.folder.iterdir()), [])
        trash = self.base / 'share/Trash/files'
        self.assertEqual((trash / 'note').read_bytes(), b'keep me')
        self.assertEqual((trash / 'two, three').read_text(), '2')

    @unittest.skipUnless(Path('/usr/bin/gio').exists(), 'requires GIO trash')
    def test_trash_scope(self):
        for name in ['a', 'b']:
            (self.folder / name).mkdir()
            (self.folder / name / 'note').write_text(name)
        self.drive(b'l hjlDyq')
        self.assertEqual((self.folder / 'a/note').read_text(), 'a')
        self.assertFalse((self.folder / 'b/note').exists())
        self.assertEqual((self.base / 'share/Trash/files/note').read_text(), 'b')


if __name__ == '__main__':
    unittest.main(verbosity=2)
