"""Theme selection on disposable homes and real Linux terminals."""
import os
import pty
import re
import subprocess
import termios
import unittest

import transfers

ESC = b'\x1b[27u'


class Themes(unittest.TestCase):
    setUp = transfers.Transfers.setUp

    def test_collection(self):
        run = subprocess.run([transfers.BINARY, '--list-themes'], cwd=self.cwd,
                             env={'HOME': str(self.home)}, capture_output=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        rows = [line.split() for line in run.stdout.decode().splitlines()]
        self.assertEqual(len(rows), 38)
        self.assertEqual(len({name for name, group in rows}), len(rows))
        self.assertEqual({group for name, group in rows}, {'dark', 'light', 'contrast'})
        self.assertIn(['paper', 'light'], rows)
        self.assertIn(['gruvbox', 'dark'], rows)
        self.assertIn(['gruvbox-light', 'light'], rows)
        self.assertFalse((self.home / '.config').exists())

    cleanup_process = transfers.Transfers.cleanup_process
    pump = transfers.Transfers.pump
    screen = transfers.Transfers.screen
    wait_for = transfers.Transfers.wait_for
    send = transfers.Transfers.send
    finish = transfers.Transfers.finish

    def start(self, theme=None, rows=24, cols=120, truecolor=True):
        self.master, self.slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        self.initial = termios.tcgetattr(self.slave)
        termios.tcsetwinsize(self.slave, (rows, cols))
        env = dict(PATH=os.defpath, HOME=str(self.home), LANG='C.UTF-8',
                   TERM='xterm-256color', XDG_CONFIG_HOME=str(self.home / 'CONFIG'))
        if truecolor:
            env['COLORTERM'] = 'truecolor'
        if theme is not None:
            env['FSX_THEME'] = theme
        self.proc = subprocess.Popen([transfers.BINARY], cwd=self.cwd, env=env,
                                     stdin=self.slave, stdout=self.slave, stderr=self.slave)
        self.addCleanup(self.cleanup_process)
        self.output = bytearray()
        self.wait_for('FSX')
        self.wait_for('BROWSE' if cols >= 60 else ': commands')

    def test_distinct_palettes(self):
        catalog = subprocess.check_output([transfers.BINARY, '--list-themes'])
        backgrounds = set()
        for line in catalog.decode().splitlines():
            name, _ = line.split()
            self.start(name)
            surfaces = frozenset(re.findall(rb'48;2;\d+;\d+;\d+', self.output))
            self.assertTrue(surfaces, name)
            self.assertNotIn(surfaces, backgrounds, name)
            backgrounds.add(surfaces)
            self.finish()
        self.assertEqual(len(backgrounds), 38)
        self.assertFalse((self.home / 'CONFIG').exists())

    def test_gruvbox_pair(self):
        self.start('GRUVBOX')
        self.assertIn(b'48;2;40;40;40', self.output)
        self.assertIn(b'48;2;250;189;47', self.output)
        self.send(b'Tgruv', '1/2')
        self.wait_for('Preview: gruvbox')
        self.send(b'\x1b[B', 'Preview: gruvbox-light')
        self.send(ESC, 'BROWSE')
        self.assertFalse(self.setting.exists())
        self.send(b'Tgruvbox-light', 'Preview: gruvbox-light')
        self.wait_for('1/1')
        self.send(b'\r', 'Theme: gruvbox-light · saved')
        self.finish()
        self.assertEqual(self.setting.read_bytes(), b'gruvbox-light\n')
        self.start()
        self.assertIn(b'48;2;251;241;199', self.output)
        self.send(b'T', 'Preview: gruvbox-light')
        self.finish(ESC + b'q')

    def test_256_colors(self):
        self.start('paper', truecolor=False)
        self.assertNotIn(b'48;2;', self.output)
        self.assertIn(b'48;5;231m', self.output)
        self.finish()

    def test_light_theme_through_tools(self):
        (self.cwd / 'stone.jpg').touch()
        self.start('paper')
        self.send(b'jV', 'Viewer')
        self.send(ESC + b'I', 'Properties')
        self.send(ESC + b'Fone', 'Find text')
        self.send(ESC + b':', 'Command')
        self.send(ESC + b'J', 'Transfer history')
        self.send(ESC + b'D', 'Trash 1?')
        self.finish(ESC + b'q')
        self.assertEqual(self.a.read_bytes(), b'original')
        self.assertEqual(re.findall(rb'[34]8;5;\d+', self.output), [])

    def test_preview_cancel(self):
        self.start()
        self.send(b'T', 'Themes')
        self.wait_for('Preview: harbor')
        self.assertIn('1/38', self.screen())
        offset = len(self.output)
        self.send(b'\x1b[B', 'Preview: aurora')
        self.assertIn(b'48;2;8;28;27', self.output[offset:])
        self.send(b'paper', 'Preview: paper')
        self.wait_for('1/1')
        self.assertIn(b'48;2;255;255;255', self.output[offset:])
        offset = len(self.output)
        self.send(ESC, 'BROWSE')
        self.assertIn(b'48;2;16;21;36', self.output[offset:])
        self.finish()
        self.assertFalse((self.home / 'CONFIG').exists())

    def test_picker_from_palette(self):
        self.start('orchid')
        self.send(b':themes\r', 'Preview: orchid')
        self.send(b'\t', '1/21')
        self.send(b'\t', '1/11')
        self.send(b'\t', '1/6')
        self.send(b'\x1b[F', 'Preview: newsprint')
        self.send(b'\x1b[H', 'Preview: eclipse')
        self.send(b'\t\x1b[6~', '21/38')
        self.send(b'\x1b[5~', 'Preview: harbor')
        self.send(b'zzzz\r', 'No matches')
        self.send(b'\x15amBer', 'Preview: amber')
        self.finish(ESC + b'q')
        self.assertFalse((self.home / 'CONFIG').exists())

    def test_minimum_size(self):
        self.start(rows=6, cols=28)
        self.send(b'Tcobaltx\x7f', 'Preview: cobalt')
        self.wait_for('Esc back')
        self.wait_for('Enter save')
        self.finish(ESC + b'q')

    def test_resize_protects_files(self):
        self.start()
        self.send(b'yjl', 'Copy 1')
        self.send(b'Tpa', 'Preview: paper')
        termios.tcsetwinsize(self.slave, (11, 80))
        self.send(b'per\rmp')
        self.wait_for('Input cancelled')
        self.finish(b'\x03')
        self.assertFalse((self.home / 'CONFIG').exists())
        self.assertEqual(list(self.z.iterdir()), [])
        self.assertEqual(self.a.read_bytes(), b'original')

    @property
    def setting(self):
        return self.home / 'CONFIG' / 'fsx' / 'theme'

    def test_save_reload_and_override(self):
        self.start()
        self.send(b'Tpaper\r', 'Theme: paper')
        self.finish()
        self.assertTrue(self.setting.is_file())
        self.assertEqual(self.setting.read_bytes(), b'paper\n')
        self.assertEqual(self.setting.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.setting.parent.stat().st_mode & 0o777, 0o700)
        self.start()
        self.assertIn(b'48;2;255;255;255', self.output)
        self.send(b'T', 'Preview: paper')
        self.finish(ESC + b'q')
        self.start('orchid')
        self.send(b'T', 'Preview: orchid')
        self.finish(ESC + b'q')
        self.assertEqual(self.setting.read_bytes(), b'paper\n')
        self.start('unknown')
        self.send(b'T', 'Preview: paper')
        self.send(b'cobalt\r', 'Theme: cobalt')
        self.finish()
        self.assertEqual(self.setting.read_bytes(), b'cobalt\n')
        self.assertEqual(list(self.setting.parent.iterdir()), [self.setting])

    def unsafe_store(self):
        self.start()
        self.send(b'T', 'Preview: harbor')
        self.send(b'paper\r', 'session only')
        self.send(b'T', 'Preview: paper')
        self.finish(ESC + b'q')
        self.assertEqual(self.a.read_bytes(), b'original')

    def test_symlink(self):
        self.setting.parent.mkdir(mode=0o700, parents=True)
        self.setting.symlink_to(self.a)
        self.unsafe_store()
        self.assertTrue(self.setting.is_symlink())

    def test_parent_symlink(self):
        self.setting.parents[1].symlink_to(self.cwd)
        self.unsafe_store()
        self.assertFalse((self.cwd / 'fsx').exists())

    def test_unrecognized_setting(self):
        self.setting.parent.mkdir(mode=0o700, parents=True)
        self.setting.write_bytes(b'other contents\n')
        self.setting.chmod(0o600)
        self.unsafe_store()
        self.assertEqual(self.setting.read_bytes(), b'other contents\n')

    def test_fifo(self):
        self.setting.parent.mkdir(mode=0o700, parents=True)
        os.mkfifo(self.setting, 0o600)
        self.unsafe_store()
        self.assertTrue(self.setting.is_fifo())

    def test_staging_conflict(self):
        self.setting.parent.mkdir(mode=0o700, parents=True)
        staging = self.setting.with_name('.theme.new')
        staging.write_bytes(b'keep')
        self.unsafe_store()
        self.assertEqual(staging.read_bytes(), b'keep')
        self.assertFalse(self.setting.exists())

    def test_bookmarks_and_theme(self):
        self.start()
        self.send(b'B', 'Bookmarked')
        bookmark = self.setting.with_name('bookmarks')
        original = bookmark.read_bytes()
        self.send(b'Tlagoon\r', 'Theme: lagoon')
        self.finish()
        self.assertEqual(bookmark.read_bytes(), original)
        self.assertTrue(self.setting.is_file())
        self.assertEqual(self.setting.read_bytes(), b'lagoon\n')

    def test_medium_width_hints(self):
        self.start(cols=38)
        self.send(b'T', 'Preview: harbor')
        self.assertIn('Esc back', self.screen())
        self.finish(ESC + b'q')

    def test_select_all(self):
        rows = subprocess.check_output([transfers.BINARY, '--list-themes']).splitlines()
        self.start()
        for pos, row in enumerate(rows):
            name = row.split()[0]
            # Select by list position, then verify the saved ID, not just the label.
            self.output.clear()
            self.send((b'T\x1b[B' if pos else b'T') + b'\r', 'Theme: ' + name.decode() + ' · saved')
            self.assertEqual(self.setting.read_bytes(), name + b'\n')
        self.finish()

    def test_reject_shared_setting(self):
        self.setting.parent.mkdir(mode=0o700, parents=True)
        self.setting.write_bytes(b'paper\n')
        self.setting.chmod(0o600)
        copy = self.z / 'sentinel'
        os.link(self.setting, copy)
        self.unsafe_store()
        self.assertTrue(self.setting.samefile(copy))
        self.assertEqual(copy.read_bytes(), b'paper\n')

    def test_staged_copy_survives_preview(self):
        self.start()
        self.send(b'yjl', 'Copy 1')
        self.send(b'Tpaper', 'Preview: paper')
        self.send(ESC, 'Copy 1')
        self.assertEqual(list(self.z.iterdir()), [])
        self.send(b'Tamber\r', 'Theme: amber')
        self.assertEqual(list(self.z.iterdir()), [])
        self.send(b'p', 'Copied 1/1')
        self.finish()
        self.assertEqual((self.z / 'a').read_bytes(), b'original')
        self.assertFalse((self.z / 'a').samefile(self.a))


if __name__ == '__main__':
    unittest.main()
