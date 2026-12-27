"""Read-only inspection in disposable Linux PTYs. Pass the built fsx path."""
import os
import sys

# This required filename also sits on sys.path for sibling test scripts.
# Resolve "import inspect" to Python's own module, never to the PTY suite.
if __name__ == 'inspect':
    from importlib.machinery import PathFinder
    from importlib.util import module_from_spec
    spec = PathFinder.find_spec('inspect', [os.path.dirname(os.__file__)])
    sys.modules[__name__] = stdlib = module_from_spec(spec)
    spec.loader.exec_module(stdlib)
elif __name__ == '__main__':
    import fcntl
    from pathlib import Path
    import pty
    import re
    import select
    import signal
    import struct
    import tempfile
    import termios
    import time
    import unittest

    BINARY = Path(sys.argv.pop(1)).resolve(strict=True)
    ESC = b'\x1b'
    END = b'\x1b[F'
    HOME = b'\x1b[H'
    PGDN = b'\x1b[6~'
    PGUP = b'\x1b[5~'


    class Inspect(unittest.TestCase):
        def setUp(self):
            temp = tempfile.TemporaryDirectory()
            self.addCleanup(temp.cleanup)
            self.base = Path(temp.name)
            self.cwd = self.base / 'cwd'
            self.cwd.mkdir()
            self.item = self.cwd / 'item'
            self.guard = self.cwd / 'zz-guard'
            self.guard.write_bytes(b'preserve sibling')
            self.original = b'first line\nsecond line\n'
            self.item.write_bytes(self.original)

        def start(self, rows=24, cols=100, memory=None):
            self.master, self.slave = pty.openpty()
            self.addCleanup(os.close, self.master)
            self.addCleanup(os.close, self.slave)
            self.initial = termios.tcgetattr(self.slave)
            self.resize(rows, cols)
            self.out = bytearray()
            self.child = os.fork()
            if not self.child:
                try:
                    os.close(self.master)
                    os.setsid()
                    fcntl.ioctl(self.slave, termios.TIOCSCTTY, 0)
                    for fd in range(3):
                        os.dup2(self.slave, fd)
                    os.close(self.slave)
                    os.chdir(self.cwd)
                    if memory:
                        import resource
                        resource.setrlimit(resource.RLIMIT_AS, (memory, memory))
                    os.execve(BINARY, [str(BINARY)], {
                        'PATH': str(self.base / 'no-programs'), 'TERM': 'xterm-256color',
                        'LANG': 'C.UTF-8', 'HOME': str(self.base),
                        **{'XDG_' + k + '_HOME': str(self.base / k)
                           for k in ('CONFIG', 'DATA', 'CACHE', 'STATE')},
                    })
                finally:
                    os._exit(127)
            self.addCleanup(self.kill)
            self.expect('marked')

        def resize(self, rows, cols):
            fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))

        def kill(self):
            if self.child:
                os.kill(self.child, signal.SIGKILL)
                os.waitpid(self.child, 0)

        def screen(self):
            # Replay cursor-addressed Ratatui changes (single-cell assertions).
            row = col = 0
            lines = {}
            for part in re.split(r'(\x1b\[[0-9;?]*[a-zA-Z])', self.out.decode(errors='replace')):
                if part.startswith('\x1b['):
                    if part.endswith('H'):
                        row, col = (int(n) for n in part[2:-1].split(';'))
                    elif part.endswith('2J'):
                        lines.clear()
                elif part:
                    old = lines.get(row, '').ljust(col)
                    lines[row] = old[:col] + part + old[col + len(part):]
                    col += len(part)
            return '\n'.join(lines[i].rstrip() for i in sorted(lines))

        def read(self):
            if select.select([self.master], [], [], 0.02)[0]:
                self.out.extend(os.read(self.master, 65536))
                return True
            return False

        def send(self, keys):
            os.write(self.master, keys)

        def expect(self, text, keys=b'', timeout=3):
            if keys:
                self.send(keys)
            elif text in self.screen():
                return self.screen()
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                if self.read() and text in self.screen():
                    return self.screen()
            self.fail(f'missing {text!r}:\n{self.screen()}')

        def finish(self, keys=b'\x03'):
            if keys:
                self.send(keys)
            deadline = time.monotonic() + 3
            while time.monotonic() < deadline:
                self.read()
                pid, status = os.waitpid(self.child, os.WNOHANG)
                if pid:
                    self.child = None
                    self.assertEqual(os.waitstatus_to_exitcode(status), 0, self.screen())
                    self.assertEqual(termios.tcgetattr(self.slave), self.initial)
                    self.assertEqual(self.guard.read_bytes(), b'preserve sibling')
                    self.assertEqual(set(self.cwd.iterdir()), {self.item, self.guard})
                    return
            self.fail('exit timeout: ' + self.screen())

        def test_control_browse(self):
            self.start()
            self.finish(b'q')
            self.assertEqual(self.item.read_bytes(), self.original)

        def test_reader(self):
            self.start()
            self.expect('Viewer', b'V')
            self.expect('66 69 72 73 74', b'x')
            self.expect('first line', b'x')
            self.expect('marked', ESC)
            self.finish(b'q')
            self.assertEqual(self.item.read_bytes(), self.original)

        def test_text_rows_and_pages(self):
            data = b''.join(b'row%03d\n' % i for i in range(90))
            self.item.write_bytes(data)
            self.start(rows=10)
            self.expect('Byte 0 / 630', b'V')
            self.expect('Byte 7 /', b'j')
            self.expect('Byte 0 /', b'k')
            self.expect('Byte 49 /', PGDN)
            self.expect('Byte 0 /', PGUP)
            self.expect('row089', END)
            self.expect('row000', HOME)
            self.expect('00000000', b'x')
            self.expect('00000070', PGDN)
            self.expect('Byte 0 /', PGUP)
            self.finish()
            self.assertEqual(self.item.read_bytes(), data)

        def test_wrap_long_line_pan_and_jump(self):
            data = b'a' * 40 + b'PANHERE' + b'b' * 200000 + b'LAST'
            self.item.write_bytes(data)
            self.start(rows=9, cols=40)
            self.expect('Text wrap', b'V')
            self.expect('PANHERE')
            self.expect('Byte 40 /', b'j')
            self.expect('Byte 0 /', b'k')
            self.assertNotIn('PANHERE', self.expect('nowrap', b'w'))
            self.expect('PANHERE', b'l')
            self.expect('Byte 4096 /', b'j')
            self.expect('Byte 40 /', b'g0x28\r')
            self.expect('Invalid byte offset', b'g999999\r')
            self.expect('Text wrap', b'w')
            self.expect('Byte 100000 /', b'g100000\r')
            self.expect('Byte 99960 /', b'k')
            self.expect('Byte 100000 /', b'j')
            self.expect('LAST', END)
            self.expect('Byte 0 /', HOME)
            self.finish()
            self.assertEqual(self.item.read_bytes(), data)

        def test_utf8_literal_and_both_chunk_directions(self):
            word = 'café'.encode()
            data = b'X' * 65534 + word + b'!' * 65529 + word
            self.item.write_bytes(data)
            self.start()
            self.expect('Hit @ 65534', b'V/' + word + b'\r')
            self.expect('Hit @ 131068', b'n')
            self.expect('Hit @ 65534', b'N')
            self.expect('No match', b'N')
            self.expect('Hit @ 131068', b'n')
            self.expect('No match', b'/absent\r')
            self.finish()
            self.assertEqual(self.item.read_bytes(), data)

        def test_overlapping_hits_and_query_cancel(self):
            self.item.write_bytes(b'ababa')
            self.start()
            self.expect('Hit @ 0', b'V/aba\r')
            self.expect('Hit @ 2', b'n')
            self.expect('Find: discard', b'/discard')
            self.expect('Hit @ 2', ESC)
            self.expect('Hit @ 0', b'N')
            self.finish()
            self.assertEqual(self.item.read_bytes(), b'ababa')

        def test_binary_and_escape_bytes(self):
            data = b'\x00\xff\x1b]2;UNSAFE\x07\x1b[2J\xc0\x80' + '\u202e'.encode()
            self.item.write_bytes(data)
            self.start()
            self.expect('Text wrap', b'V')
            self.expect('00 ff 1b 5d', b'x')
            self.expect('Invalid hex pairs', b'?fff\r')
            self.expect('Invalid hex pairs', b'?+1\r')
            self.expect('Hit @ 1', b'?ff 1B\r')
            self.expect('ff 1b 5d', b'g1\r')
            self.finish()
            self.assertNotIn(b'\x1b]2;UNSAFE', self.out)
            self.assertNotIn('\u202e'.encode(), self.out)
            self.assertEqual(self.item.read_bytes(), data)

        def test_query_limit_and_crlf(self):
            data = b'a' * 256 + b'\r\nsecond\r\n'
            self.item.write_bytes(data)
            self.start()
            self.assertNotIn('�', self.expect('Byte 0 / 266', b'V'))
            self.expect('256 B limit', b'/' + b'a' * 257 + b'\r')
            self.expect('Hit @ 0', b'\x7fa\r')
            self.finish()
            self.assertEqual(self.item.read_bytes(), data)

        def test_empty(self):
            self.item.write_bytes(b'')
            self.start(rows=6, cols=28)
            self.expect('Byte 0 / 0  EOF', b'V')
            self.expect('No match', END + PGDN + PGUP + b'x/abc\r')
            self.expect('marked', ESC)
            self.finish(b'q')
            self.assertEqual(self.item.read_bytes(), b'')

        def test_sparse_limit_continue_and_tail(self):
            size = 1 << 40
            off = 8 * 1024**2 + 5
            with self.item.open('wb') as f:
                f.seek(off)
                f.write(b'NEEDLE')
                f.seek(size - 4)
                f.write(b'TAIL')
            self.start(memory=128 * 1024**2)
            self.expect('8 MiB limit', b'V/NEEDLE\r', timeout=6)
            self.expect(f'Hit @ {off}', b'n')
            self.expect('TAIL', b'x' + END)
            self.expect('Byte 0 /', HOME)
            self.finish()
            self.assertEqual(self.item.stat().st_size, size)
            with self.item.open('rb') as f:
                f.seek(off)
                self.assertEqual(f.read(6), b'NEEDLE')
                f.seek(-4, 2)
                self.assertEqual(f.read(), b'TAIL')

        def test_cancel_search(self):
            with self.item.open('wb') as f:
                f.truncate(1 << 32)
            self.start()
            self.expect('Search cancelled', b'V/no-such-hit\r' + ESC)
            self.expect('marked', ESC)
            self.finish(b'q')
            self.assertEqual(self.item.stat().st_size, 1 << 32)

        def test_modal_paste_resize_does_not_dispatch(self):
            self.start()
            self.expect('Viewer', b'V')
            self.send(b'\x1b[200~Dyq\x1b[201~Dyapwned\r')
            self.expect('Hex', b'x')
            self.resize(3, 12)
            self.expect('resize')
            # Drain the compact input before the next SIGWINCH. Crossterm
            # can coalesce simultaneous tty/resize readiness on Linux.
            self.send(b'Dyaoops\r')
            time.sleep(0.1)
            self.resize(10, 52)
            self.expect('Viewer')
            self.expect('Text nowrap', b'x')
            self.expect('marked', ESC)
            self.finish(b'q')
            self.assertEqual(self.item.read_bytes(), self.original)

        def test_properties(self):
            self.item.chmod(0o640)
            os.link(self.item, self.base / 'alias')
            os.utime(self.item, ns=(0, 951782400123456789))
            st = self.item.stat()
            self.start()
            self.expect('Properties', b'I')
            for label in ('regular file', f'{len(self.original)} bytes', 'Mode      0640',
                          f'Owner UID {st.st_uid}', f'Group GID {st.st_gid}', 'Links     2',
                          f'Inode     {st.st_ino}', '2000-02-29 00:00:00.123456789 UTC',
                          'Changed', 'Accessed', f'On disk   {st.st_blocks * 512} bytes'):
                self.expect(label)
            self.finish()
            self.assertEqual(self.item.read_bytes(), self.original)
            self.assertTrue(self.item.samefile(self.base / 'alias'))

        def test_raw_name_and_symlink(self):
            self.item.unlink()
            self.item = self.cwd / os.fsdecode(b'a\xff\x1b]2;X\x07')
            dest = self.base / 'outside'
            dest.write_bytes(b'do not display target bytes')
            self.item.symlink_to(dest)
            self.start()
            self.expect('Select a regular file', b'V')
            self.expect('marked', ESC)
            self.expect('Select a directory', b'z')
            self.expect('marked', ESC)
            self.expect('Target    ' + str(dest), b'I')
            self.expect(r'a\xff\u{1b}')
            self.finish()
            self.assertNotIn(b'do not display target bytes', self.out)
            self.assertNotIn(b'\x1b]2;X', self.out)
            self.assertTrue(self.item.is_symlink())
            self.assertEqual(os.readlink(self.item), str(dest))
            self.assertEqual(dest.read_bytes(), b'do not display target bytes')

        def test_fifo(self):
            self.item.unlink()
            os.mkfifo(self.item)
            self.start()
            self.expect('Select a regular file', b'V')
            self.expect('marked', ESC)
            self.expect('FIFO', b'I')
            self.finish()
            self.assertTrue(self.item.is_fifo())

        def test_stale_before_open(self):
            self.start()
            saved = self.item.rename(self.base / 'saved')
            self.item.write_bytes(b'REPLACEMENT')
            for key in (b'V', b'I', b'z'):
                self.expect('entry changed', key)
                self.expect('marked', ESC)
            self.finish(b'q')
            self.assertNotIn(b'REPLACEMENT', self.out)
            self.assertEqual(self.item.read_bytes(), b'REPLACEMENT')
            self.assertEqual(saved.read_bytes(), self.original)

        def test_truncated_while_viewing(self):
            self.start()
            self.expect('Viewer', b'V')
            self.item.write_bytes(b'new')
            self.expect('entry changed', END)
            self.finish()
            self.assertEqual(self.item.read_bytes(), b'new')

        def test_symlink_ancestor_rejected(self):
            self.start()
            moved = self.cwd.rename(self.base / 'moved')
            self.cwd.symlink_to(moved)
            self.expect('Error:', b'V')
            self.finish()
            self.assertTrue(self.cwd.is_symlink())
            self.assertEqual(self.item.read_bytes(), self.original)

        def deny(self, path):
            mode = path.stat().st_mode
            path.chmod(0)
            self.addCleanup(path.chmod, mode)
            self.assertFalse(os.access(path, os.R_OK), 'must run unprivileged')

        def test_unreadable_file(self):
            self.deny(self.item)
            self.start()
            self.expect('Permission denied', b'V')
            self.finish()
            self.item.chmod(0o600)
            self.assertEqual(self.item.read_bytes(), self.original)

        def folder(self):
            self.item.unlink()
            self.item.mkdir()
            return self.item

        def test_usage(self):
            folder = self.folder()
            sub = folder / 'sub'
            sub.mkdir()
            (sub / 'one').write_bytes(b'x' * 1024)
            os.link(sub / 'one', sub / 'two')
            (folder / '.hidden').write_bytes(b'12345')
            (folder / 'small').write_bytes(b'123456')
            os.mkfifo(sub / 'fifo')
            (sub / 'loop').symlink_to(folder)
            (folder / 'outside').symlink_to(self.guard)
            self.start()
            self.expect('Disk usage', b'z')
            self.expect('Total: 2059 bytes')
            self.expect('Files 4  Dirs 1  Errors 0')
            self.expect('Skipped: 2 links, 1 special')
            self.expect('1. 2.0 KiB  sub/  2048 bytes  2 files')
            self.expect('2. 6 B  small')
            self.expect('3. 5 B  .hidden')
            self.finish()
            self.assertTrue((sub / 'one').samefile(sub / 'two'))
            self.assertEqual((sub / 'two').read_bytes(), b'x' * 1024)
            self.assertEqual((folder / '.hidden').read_bytes(), b'12345')
            self.assertEqual((folder / 'small').read_bytes(), b'123456')
            self.assertTrue((sub / 'fifo').is_fifo())
            self.assertEqual(os.readlink(sub / 'loop'), str(folder))
            self.assertEqual(os.readlink(folder / 'outside'), str(self.guard))

        def test_usage_partial(self):
            folder = self.folder()
            denied = folder / 'denied'
            denied.mkdir()
            self.deny(denied)
            (folder / 'ok').write_bytes(b'ok')
            self.start()
            self.expect('Partial: Permission denied', b'z')
            self.expect('Total: 2 bytes')
            self.expect('Files 1  Dirs 1  Errors 1')
            self.finish()
            self.assertEqual((folder / 'ok').read_bytes(), b'ok')
            self.assertTrue(denied.is_dir())

        def test_usage_depth(self):
            deep = self.folder().joinpath(*(['d'] * 66))
            deep.mkdir(parents=True)
            (deep / 'past').write_bytes(b'not counted')
            self.start()
            self.expect('Partial: depth limit 64', b'z')
            self.expect('Files 0  Dirs 65  Errors 1')
            self.finish()
            self.assertEqual((deep / 'past').read_bytes(), b'not counted')

        def test_usage_ranking_and_scroll(self):
            folder = self.folder()
            for i in range(260):
                (folder / f'f{i:03}').write_bytes(b'x' * i)
            self.start(rows=12)
            self.expect('Largest 256/260 children', b'z')
            self.expect('1. 259 B  f259')
            self.expect('256. 4 B  f004', END)
            self.expect('Largest 256/260 children', HOME)
            self.finish()
            self.assertEqual({p.name: p.read_bytes() for p in folder.iterdir()},
                             {f'f{i:03}': b'x' * i for i in range(260)})

        def test_usage_cancel(self):
            folder = self.folder()
            for i in range(4000):
                os.link(self.guard, folder / str(i))
            self.start()
            self.expect('Scanning:', b'z')
            self.expect('marked', ESC)
            self.expect('Properties', b'I')
            self.finish()
            self.assertEqual(self.guard.stat().st_nlink, 4001)
            self.assertTrue(all(p.samefile(self.guard) for p in folder.iterdir()))

        def test_usage_entry_limit(self):
            folder = self.folder()
            # More than the walk cap, but only eleven small regular inodes.
            seeds = [self.base / str(i) for i in range(11)]
            for seed in seeds:
                seed.write_bytes(b'!')
            for i in range(100001):
                os.link(seeds[i % len(seeds)], folder / str(i))
            self.start(memory=128 * 1024**2)
            self.expect('Partial: entry limit 100000', b'z', timeout=15)
            self.expect('Total: 100000 bytes')
            self.expect('Largest 256/100000 children')
            self.finish()
            self.assertEqual(sum(p.stat().st_nlink - 1 for p in seeds), 100001)
            self.assertTrue(all(p.read_bytes() == b'!' for p in seeds))

        def test_no_selection_and_prompt_isolation(self):
            self.start()
            self.expect('No visible entries', b'/VIz\r')
            self.expect('No selection', b'V')
            self.expect('No visible entries', ESC)
            self.finish(b'q')
            self.assertEqual(self.item.read_bytes(), self.original)

        def test_narrow_properties_and_pan(self):
            self.start(rows=7, cols=32)
            self.expect('Properties', b'I')
            self.expect('Accessed', END)
            self.expect('col 9', b'l')
            self.expect('col 1', b'h')
            self.expect('regular file', HOME)
            self.finish()
            self.assertEqual(self.item.read_bytes(), self.original)

        def test_signal_while_searching(self):
            with self.item.open('wb') as f:
                f.truncate(1 << 32)
            self.start()
            self.expect('Searching:', b'V/missing\r')
            os.kill(self.child, signal.SIGTERM)
            self.finish(b'')
            self.assertEqual(self.item.stat().st_size, 1 << 32)


    unittest.main(verbosity=2)
