"""Real, disposable FSX PTYs. Run with python3 -B tests/finder.py /absolute/fsx."""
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


class Finder(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.root = self.base / 'root'
        self.root.mkdir()
        self.sub = self.root / 'docs'
        self.sub.mkdir()
        self.note = self.sub / 'Needle.txt'
        self.note.write_bytes(b'first\nGreen Needle here\n')
        self.guard = self.base / 'outside'
        self.guard.write_bytes(b'outside Needle')

    def resize(self, rows, cols):
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))

    def snapshot(self):
        # Exclude atime; include inode, mode, nanosecond ctime and size even
        # for symlinks, sparse files and FIFOs. Don't follow or open them.
        def stamp(p):
            st = p.lstat()
            return st.st_ino, st.st_mode, st.st_ctime_ns, st.st_size
        return {p: stamp(p) for p in self.base.rglob('*')}

    def start(self, rows=18, cols=110):
        self.before = self.snapshot()
        self.master, self.slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        self.resize(rows, cols)
        self.original = termios.tcgetattr(self.slave)
        self.output = bytearray()
        self.child = os.fork()
        if not self.child:
            try:
                os.close(self.master)
                os.setsid()
                fcntl.ioctl(self.slave, termios.TIOCSCTTY, 0)
                for fd in range(3):
                    os.dup2(self.slave, fd)
                os.close(self.slave)
                os.chdir(self.root)
                env = {'TERM': 'xterm-256color', 'LANG': 'C.UTF-8',
                       'HOME': str(self.base), 'PATH': str(self.base / 'empty')}
                for key in ('DATA', 'CONFIG', 'CACHE', 'STATE'):
                    env[f'XDG_{key}_HOME'] = str(self.base / key)
                os.execve(BINARY, [str(BINARY)], env)
            finally:
                os._exit(127)
        self.addCleanup(self.reap)
        self.wait('FSX')

    def reap(self):
        if self.child:
            try:
                os.kill(self.child, signal.SIGKILL)
            finally:
                os.waitpid(self.child, 0)

    def send(self, keys):
        os.write(self.master, keys.encode() if isinstance(keys, str) else keys)

    def read(self):
        if select.select([self.master], [], [], 0.02)[0]:
            self.output.extend(os.read(self.master, 65536))

    def wait(self, *parts, timeout=4):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.read()
            screen = '\n'.join(screen_rows(self.output).values())
            if all(p in screen for p in parts):
                return screen
        self.fail(f'timed out waiting for {parts!r}:\n{screen}')

    def finish(self, keys=b'q'):
        if keys:
            self.send(keys)
        end = time.monotonic() + 3
        while time.monotonic() < end:
            self.read()
            pid, code = os.waitpid(self.child, os.WNOHANG)
            if pid:
                self.child = None
                self.assertEqual(os.waitstatus_to_exitcode(code), 0)
                self.assertEqual(termios.tcgetattr(self.slave), self.original)
                self.assertEqual(self.before, self.snapshot())
                self.assertEqual(self.guard.read_bytes(), b'outside Needle')
                return
        self.fail('FSX did not exit')

    def test_baseline_control(self):
        self.start()
        self.send(b'l')
        self.wait('0 marked · Needle.txt')
        self.finish()
        self.assertEqual(self.note.read_bytes(), b'first\nGreen Needle here\n')

    def test_recursive_name(self):
        self.start()
        self.send(b'ftxt')
        self.wait('Find name', 'docs/Needle.txt', 'Done', '1 hit', 'Enter reveal')
        self.send(b'\r')
        self.wait('0 marked · Needle.txt', 'Green Needle here')
        self.finish()
        self.assertEqual(self.note.read_bytes(), b'first\nGreen Needle here\n')


    def test_literal_lines_highlight_and_case(self):
        data = b'First\nabc*DEF\nabcXDEF\nABC*def ABC*def\n'
        self.note.write_bytes(data)
        self.start()
        self.send('Fabc*DEF')
        screen = self.wait('Find text', 'Done · 2 hits', 'docs/Needle.txt:2  abc*DEF',
                           'docs/Needle.txt:4  ABC*def')
        self.assertNotIn('abcXDEF', screen)
        self.assertIn(b'48;5;3mabc*DEF', self.output, 'missing match background')
        self.send('\t')
        screen = self.wait('exact', 'Done · 1 hit', 'docs/Needle.txt:2  abc*DEF')
        self.assertNotIn('ABC*def', screen)
        self.send('\r')
        self.wait('0 marked · Needle.txt')
        self.finish()
        self.assertEqual(self.note.read_bytes(), data)

    def test_unicode_wildcard_backspace_case(self):
        path = self.sub / 'Café.Été'
        path.write_text('İ ♥ ÉTÉ')
        self.start()
        self.send('fC*fÉ.étX\x7fé')
        self.wait('Done · 1 hit', 'docs/Café.Été')
        self.send('\t')
        self.wait('exact', 'Done · 0 hits')
        self.send('\r\t')
        self.wait('fold', 'Done · 1 hit')
        self.send('\x1b')
        self.wait('0 marked · docs')
        self.send('Fété')
        self.wait('Done · 1 hit', 'docs/Café.Été:1  İ ♥ ÉTÉ')
        self.finish(b'\x03')
        self.assertEqual(path.read_text(), 'İ ♥ ÉTÉ')

    def test_native_bytes_and_escaped_controls(self):
        path = self.sub / os.fsdecode(b'odd\xff\x1b[2J')
        path.write_bytes(b'findme\x1b]52;c;HELLO\x07')
        sibling = self.sub / r'odd\xff\x1b[2J'
        sibling.write_bytes(b'sibling')
        self.start()
        self.send('Ffindme')
        self.wait('Done · 1 hit', r'docs/odd\xff\u{1b}[2J:1', r'findme\u{1b}]52;c;HELLO\u{7}')
        self.assertNotIn(b'\x1b]52', self.output)
        self.send('\r')
        self.wait(r'0 marked · odd\xff\u{1b}[2J')
        self.finish()
        self.assertEqual(path.read_bytes(), b'findme\x1b]52;c;HELLO\x07')
        self.assertEqual(sibling.read_bytes(), b'sibling')

    def test_hidden_and_symlink_boundaries(self):
        dot = self.sub / '.dot'
        dot.mkdir()
        (dot / 'Needle2').write_text('Needle')
        (self.root / '.Needle3').write_text('Needle')
        (self.sub / 'loop').symlink_to(self.root)
        (self.root / 'exit').symlink_to(self.base)
        (self.sub / 'outside').symlink_to(self.guard)
        self.start()
        self.send('Fneedle')
        screen = self.wait('visible', 'Done · 1 hit', 'hidden:2', 'link:3')
        self.assertNotIn('outside Needle', screen)
        self.send('\x1b')
        self.wait('0 marked · docs')
        self.send('.fneedle*')
        self.wait('all', 'Done · 2 hits', 'docs/.dot/Needle2', 'docs/Needle.txt')
        self.send('\x7f')
        self.wait('Done · 3 hits', '.Needle3')
        self.finish(b'\x03')
        self.assertEqual((dot / 'Needle2').read_text(), 'Needle')

    def test_limits_binary_fifo_unreadable_and_retry(self):
        bad = self.sub / 'denied'
        bad.write_bytes(b'Needle')
        bad.chmod(0)
        self.addCleanup(bad.chmod, 0o600)
        folder = self.sub / 'blocked'
        folder.mkdir()
        (folder / 'inner').write_text('Needle')
        folder.chmod(0)
        self.addCleanup(folder.chmod, 0o700)
        os.mkfifo(self.sub / 'fifo')
        (self.sub / 'null').write_bytes(b'Needle\n\x00')
        (self.sub / 'invalid').write_bytes(b'Needle\n\xfa')
        with (self.sub / 'giant').open('wb') as f:
            f.write(b'Needle')
            f.truncate(1 << 34)
        self.start()
        self.send('Fneedle')
        self.wait('Done · 1 hit', 'binary:2', 'special:1', 'errors:2', 'large:1')
        bad.chmod(0o600)
        folder.chmod(0o700)
        self.before = self.snapshot()
        self.send(b'\x1b[15~')
        screen = self.wait('Done · 3 hits', 'docs/blocked/inner:1', 'docs/denied:1')
        self.assertNotIn('errors:', screen)
        self.finish(b'\x03')
        self.assertEqual(bad.read_bytes(), b'Needle')
        self.assertTrue((self.sub / 'fifo').is_fifo())
        self.assertEqual((self.sub / 'giant').stat().st_size, 1 << 34)

    def test_cancel_restores_view_and_modal_owns_paste(self):
        (self.root / 'dont').write_text('second')
        self.start()
        self.send('/do\ry ')
        self.wait('1 marked · dont', '/do')
        self.send(b'fDyaq\x1b[200~NEW\rp\x1b[201~')
        screen = self.wait('Dyaq', 'Done · 0 hits')
        self.assertNotIn('NEW', screen)
        self.send('\x1b')
        self.wait('1 marked · dont', '/do', 'Copy 1')
        self.finish()
        self.assertEqual((self.root / 'dont').read_text(), 'second')

    def test_stale_replaced_file_and_refresh(self):
        self.start()
        self.send('Fneedle')
        self.wait('Done · 1 hit', 'docs/Needle.txt:2')
        old = self.note.rename(self.sub / 'old')
        self.note.write_text('replacement')
        self.before = self.snapshot()
        self.send('\r')
        self.wait('Stale hit', 'F5 retry', 'Find text')
        self.send(b'\x1b[15~')
        self.wait('Done · 1 hit', 'docs/old:2')
        self.send('\r')
        self.wait('0 marked · old')
        self.finish()
        self.assertEqual(self.note.read_text(), 'replacement')
        self.assertEqual(old.read_bytes(), b'first\nGreen Needle here\n')

    def test_stale_parent_symlink_to_original(self):
        self.start()
        self.send('ftxt')
        self.wait('Done · 1 hit', 'docs/Needle.txt')
        moved = self.sub.rename(self.base / 'displaced')
        self.sub.symlink_to(moved)
        self.before = self.snapshot()
        self.send('\r')
        self.wait('Stale hit', 'Find name')
        self.send('\x1b')
        self.wait('0 marked · docs')
        self.finish()
        self.assertEqual((moved / self.note.name).read_bytes(), b'first\nGreen Needle here\n')

    def test_navigation_scroll_and_focus(self):
        for i in range(21):
            (self.sub / f'item-{i:02}').write_text(f'file-{i:02}')
        self.start(9, 70)
        self.send('fitem')
        self.wait('Done · 21 hits', '1/21')
        self.send(b'\x1b[6~')
        self.wait('6/21')
        self.send(b'\x1b[5~')
        self.wait(' 1/21')
        self.send(b'\x1b[F')
        self.wait(' 21/21')
        self.send(b'\x1b[H\x1b[B\x1b[B\x1b[A')
        screen = self.wait(' 2/21', '› docs/item')
        name = screen.split('› docs/')[1].split()[0]
        self.send('\r')
        self.wait('0 marked · ' + name)
        self.finish()
        self.assertEqual((self.sub / name).read_text(), name.replace('item', 'file'))

    def test_resize_block_invisible_enter(self):
        self.start(6, 28)
        self.send('ftxt')
        self.wait('Find name', 'Done · 1 hit', 'docs/Needle.txt', 'reveal')
        self.resize(4, 24)
        self.wait('Resize')
        # Wait for the compact frames before growing: keys read after a
        # resize legitimately belong to the newly visible prompt.
        keys = b'\rDyaq'
        frames = self.output.count(b'\x1b[?25l')
        self.send(keys)
        end = time.monotonic() + 2
        while self.output.count(b'\x1b[?25l') < frames + len(keys):
            self.assertLess(time.monotonic(), end, 'compact input not consumed')
            self.read()
        self.resize(12, 72)
        self.wait('Done · 1 hit', 'Find name', 'docs/Needle.txt')
        self.send('\x1b')
        self.wait('0 marked · docs')
        self.finish()

    def test_long_line_and_file_boundary(self):
        data = b'x' * (256 * 1024 - 6) + b'Needle'
        self.note.write_bytes(data)
        (self.sub / 'larger').write_bytes(data + b'!')
        self.start()
        self.send('Fneedle')
        self.wait('Done · 1 hit', 'large:1', 'Needle.txt:1  …', 'xxxNeedle')
        self.assertLess(len(self.output), 32000)
        self.finish(b'\x03')
        self.assertEqual(self.note.read_bytes(), data)

    def test_depth_and_hit_cap(self):
        deep = self.sub.joinpath(*(['d'] * 51))
        deep.mkdir(parents=True)
        (deep / 'buried').write_text('hidden by depth')
        self.note.write_bytes(b'one\n' * 800)
        self.start()
        self.send('fburied')
        self.wait('Done · 0 hits', 'depth:1')
        self.send('\x1b')
        self.wait('0 marked · docs')
        self.send('Fone')
        self.wait('Limit: hits · 512 hits')
        self.send(b'\x1b[F')
        self.wait('512/512', '› docs/Needle.txt:512')
        self.finish(b'\x03')

    def test_total_byte_cap(self):
        self.note.write_bytes(b'\x00' * (256 * 1024))
        for i in range(256):
            os.link(self.note, self.sub / str(i))
        self.start()
        self.send('Fmissing')
        self.wait('Limit: bytes', 'binary:256', '0 hits', timeout=10)
        self.finish(b'\x03')

    def test_entry_budget(self):
        for i in range(20000):
            os.link(self.note, self.sub / str(i))
        self.start()
        self.send('fmissing')
        self.wait('Limit: entries', '20000 seen', '0 hits', timeout=15)
        self.finish(b'\x03')

    def test_root_replaced_before_query(self):
        self.start()
        self.send('f')
        self.wait('Find name')
        original = self.root.rename(self.base / 'old')
        self.root.mkdir()
        (self.root / 'fraud.txt').write_text('replacement')
        self.before = self.snapshot()
        self.send('txt')
        screen = self.wait('Search error', 'directory changed')
        self.assertNotIn('fraud.txt', screen)
        self.root.rename(self.base / 'replacement')
        original.rename(self.root)
        self.before = self.snapshot()
        self.send(b'\x1b[15~')
        self.wait('Done · 1 hit', 'docs/Needle.txt')
        self.finish(b'\x03')
        self.assertEqual((self.base / 'replacement' / 'fraud.txt').read_text(), 'replacement')

    def test_folder_reveal_is_not_enter(self):
        self.start()
        self.send('fdocs')
        self.wait('Done · 1 hit', '› docs/')
        self.send('\r')
        self.wait('0 marked · docs')
        self.finish()

    def test_symlink_name_reveal_does_not_follow(self):
        target = self.base / 'external'
        target.mkdir()
        (target / 'link-hidden').write_text('untouched')
        (self.sub / 'link-name').symlink_to(target)
        self.start()
        self.send('flink')
        self.wait('Done · 1 hit', 'docs/link-name@')
        self.send('\r')
        self.wait('0 marked · link-name', 'Link →')
        self.finish()
        self.assertEqual((target / 'link-hidden').read_text(), 'untouched')

    def test_query_limit_and_clear(self):
        self.start()
        self.send('f' + 'x' * 129)
        self.wait('Query limit: 128 bytes', 'Done · 0 hits', timeout=8)
        self.send(b'\x7f' * 128)
        self.wait('Type a name', timeout=8)
        self.send('txt')
        self.wait('Done · 1 hit', 'docs/Needle.txt')
        self.finish(b'\x03')

    def test_denied_files_dont_consume_read_budget(self):
        bad = self.sub / 'denied'
        bad.write_bytes(b'x' * (256 * 1024))
        for i in range(256):
            os.link(bad, self.sub / str(i))
        bad.chmod(0)
        self.addCleanup(bad.chmod, 0o600)
        self.start()
        self.send('Fneedle')
        self.wait('Done · 1 hit', 'errors:257', 'docs/Needle.txt:2')
        self.finish(b'\x03')

    def test_stale_notice_clears_on_move(self):
        other = self.sub / 'other.txt'
        other.write_text('other document')
        self.start()
        self.send('ftxt')
        screen = self.wait('Done · 2 hits', '› docs/')
        name = screen.split('› docs/')[1].split()[0]
        gone = self.sub / name
        remaining = self.note if gone == other else other
        gone.unlink()
        self.before = self.snapshot()
        self.send('\r')
        self.wait('Stale hit')
        self.send(b'\x1b[B')
        screen = self.wait('› docs/' + remaining.name, '2/2')
        self.assertNotIn('Stale hit', screen)
        self.send('\r')
        self.wait('0 marked · ' + remaining.name)
        self.finish()
        self.assertFalse(gone.exists())

    def test_clipped_content_keeps_line_number(self):
        self.note.write_text('z' * 64 + 'word')
        self.start(6, 28)
        self.send('Fword')
        self.wait('Done · 1 hit', '.txt:1', 'word')
        self.finish(b'\x03')

    def workload(self):
        self.note.write_bytes(b'partial\n' + b'n\n' * 128000)
        for i in range(200):
            os.link(self.note, self.sub / str(i))
        self.start()
        self.send('Fpartial')
        self.wait('Scanning', ':1  partial')

    def test_cancel_while_partial(self):
        self.workload()
        self.send('\x1b')
        self.wait('0 marked · docs', timeout=1.5)
        self.finish()
        self.assertEqual(self.note.read_bytes(), b'partial\n' + b'n\n' * 128000)

    def test_edit_invalidates_partial_and_enter(self):
        self.workload()
        self.send('X\r')
        screen = self.wait('partialX', 'Scanning · 0 hits', timeout=1.5)
        self.assertNotIn(':1  partial', screen)
        self.send('\x1b')
        self.wait('0 marked · docs', timeout=1.5)
        self.finish()

    def test_signal_while_partial(self):
        self.workload()
        os.kill(self.child, signal.SIGTERM)
        self.finish(None)

    def test_ctrl_c_while_partial(self):
        self.workload()
        self.finish(b'\x03')

if __name__ == '__main__':
    unittest.main(verbosity=2)
