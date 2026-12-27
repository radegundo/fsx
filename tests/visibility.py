"""Action review regressions. Use the same disposable PTY fixtures as safety.py."""
import os
import pty
import subprocess
import termios
import unittest

import terminal_safety as harness


class Visibility(unittest.TestCase):
    drive = harness.TerminalSafety.drive
    setUp = harness.TerminalSafety.setUp

    def test_marked_review(self):
        first = self.note.rename(self.folder / '界A')
        second = self.folder / '界\u1161A'
        second.write_bytes(b'other')
        output = self.drive(b'*Dnq', cols=65, rows=10)
        self.assertIn(br'"\u{754c}A"', output)
        self.assertIn(br'"\u{754c,1161}A"', output)
        self.assertEqual((first.read_bytes(), second.read_bytes()), (b'keep me', b'other'))

    def test_clipped_rename(self):
        path = self.note.rename(self.folder / ('x' * 50 + 'ZETA'))
        original = path.stat().st_ino
        for keys in (b'Rnew\rq', b':R\rnew\rq'):
            self.assertIn(b'Blocked', self.drive(keys, cols=28, rows=6))
            self.assertEqual(path.stat().st_ino, original)
            self.assertFalse((self.folder / 'new').exists())

    def test_visible_rename(self):
        path = self.note.rename(self.folder / '界\u1162A')
        original = path.stat().st_ino
        output = self.drive(b'Rnew\rq', cols=28, rows=6)
        self.assertIn(br'"\u{754c,1162}A"', output)
        self.assertEqual((self.folder / 'new').stat().st_ino, original)

    def test_redirected_or_other_display(self):
        master, slave = pty.openpty()
        other_master, other = pty.openpty()
        for fd in (master, slave, other_master, other):
            self.addCleanup(os.close, fd)
        for fd in (slave, other):
            termios.tcsetwinsize(fd, (18, 96))
        initial = termios.tcgetattr(slave)
        for display in (subprocess.PIPE, other):
            result = subprocess.run(
                [harness.BINARY], cwd=self.folder, stdin=slave, stdout=display,
                stderr=subprocess.PIPE, timeout=3,
                env={'HOME': str(self.base), 'PATH': os.defpath, 'TERM': 'xterm'},
            )
            self.assertGreater(result.returncode, 0)
            self.assertNotIn(b'panicked', result.stderr)
            self.assertFalse(result.stdout)
            self.assertEqual(termios.tcgetattr(slave), initial)
            self.assertEqual(self.note.read_bytes(), b'keep me')


if __name__ == '__main__':
    unittest.main()
