"""Exercise the startup contract in a real PTY and without one."""
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unittest

FSX = Path(sys.argv.pop(1)).resolve(strict=True)


class Launch(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.env = dict(PATH=os.defpath, LANG='C.UTF-8', TERM='xterm-256color',
                        HOME=tmp.name, XDG_DATA_HOME=tmp.name + '/share')
        self.folder = self.base / 'demo folder'
        self.folder.mkdir()
        (self.folder / 'aaa').write_bytes(b'wrong-file')
        (self.folder / 'chosen').write_bytes(b'focused-marker')

    def plain(self, *args):
        return subprocess.run([FSX, *args], env=self.env, cwd=self.base,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=4)

    def show(self, *args):
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 26, 120, 0, 0))
        initial = termios.tcgetattr(slave)
        with subprocess.Popen([FSX, *args], cwd=self.base, env=self.env,
                              stdin=slave, stdout=slave, stderr=slave) as proc:
            output = bytearray()
            sent = False
            try:
                until = time.monotonic() + 4
                while time.monotonic() < until:
                    if select.select([master], [], [], 0.02)[0]:
                        output.extend(os.read(master, 65536))
                    if not sent and b'FSX' in output and not termios.tcgetattr(slave)[3] & termios.ICANON:
                        os.write(master, b'q')
                        sent = True
                    if proc.poll() is not None and not select.select([master], [], [], 0)[0]:
                        break
                self.assertEqual(proc.poll(), 0, output[-240:])
                self.assertTrue(sent)
                self.assertEqual(termios.tcgetattr(slave), initial)
                return bytes(output)
            finally:
                if proc.poll() is None:
                    proc.kill()

    def test_help_without_tty(self):
        for flag in ('-h', '--help'):
            with self.subTest(flag=flag):
                result = self.plain(flag)
                self.assertEqual(result.returncode, 0)
                self.assertIn(b'--select', result.stdout)
                self.assertNotIn(b'\x1b', result.stdout)
                self.assertFalse(result.stderr)

    def test_version_without_tty(self):
        result = self.plain('--version')
        self.assertEqual(result.returncode, 0)
        self.assertRegex(result.stdout, rb'^fsx [0-9]+\.[0-9]+\.[0-9]+')

    def test_reveal_relative(self):
        self.assertIn(b'focused-marker', self.show('--select', 'demo folder/chosen'))

    def test_select_directory_not_enter(self):
        target = self.folder / 'zzz'
        target.mkdir()
        (target / 'child').write_bytes(b'should-not-be-in-editor')
        screen = self.show('--select', target)
        self.assertIn(b'zzz/', screen)
        self.assertIn(b'child', screen)
        self.assertNotIn(b'should-not-be-in-editor', screen)

    def test_hidden_native_bytes(self):
        target = self.folder / os.fsdecode(b'.native\xff')
        target.write_bytes(b'hidden-marker')
        self.assertIn(b'hidden-marker', self.show('--select', target))

    def test_link_is_selected_not_followed(self):
        link = self.folder / 'link'
        link.symlink_to('nowhere-unique')
        self.assertIn(b'nowhere-unique', self.show('--select', link))
        self.assertTrue(link.is_symlink())

    def test_literal_dash_directory(self):
        self.folder.rename(self.base / '--help')
        self.assertIn(b'wrong-file', self.show('--', '--help'))

    def test_bad_arguments(self):
        for args in [('--unknown',), ('--select',), ('--select', 'missing'),
                     ('--select', 'demo folder/.'), ('--select', ''),
                     ('--select', '/'), ('--help', 'extra'), ('demo folder', 'extra')]:
            with self.subTest(args=args):
                result = self.plain(*args)
                self.assertNotEqual(result.returncode, 0)
                self.assertTrue(result.stderr)
                self.assertNotIn(b'\x1b[?1049h', result.stdout)

    def test_plain_file_still_rejected(self):
        result = self.plain(self.folder / 'chosen')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual((self.folder / 'chosen').read_bytes(), b'focused-marker')

    def test_directory_argument_preserved(self):
        self.assertIn(b'wrong-file', self.show(self.folder))


if __name__ == '__main__':
    unittest.main(verbosity=2)
