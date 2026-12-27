"""Linux terminal regression tests. Run after cargo build, passing the binary path."""

import fcntl
import os
from pathlib import Path
import pty
import select
import signal
import struct
import sys
import tempfile
import termios
import time
import unittest

BINARY = Path(sys.argv.pop(1) if len(sys.argv) > 1 else 'target/debug/fsx').resolve(strict=True)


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


if __name__ == '__main__':
    unittest.main(verbosity=2)
