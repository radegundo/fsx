"""Resize during a filename must never turn typed text into file operations."""
import os
import termios
import unittest

import integration


class ResizeInput(unittest.TestCase):
    # Detached PTY: a key can reach the app before the idle size check.
    setUp = integration.Workflows.setUp
    start = integration.Workflows.start
    cleanup_process = integration.Workflows.cleanup_process
    pump = integration.Workflows.pump
    screen = integration.Workflows.screen
    wait_for = integration.Workflows.wait_for
    send = integration.Workflows.send
    finish = integration.Workflows.finish

    def stage(self, controlling=False):
        self.parcel = self.z / 'parcel'
        self.parcel.write_bytes(b'copy sentinel')
        self.before = self.snapshot()
        if controlling:
            integration.transfers.Transfers.start(self)
        else:
            self.start()
        self.send(b'\\\tgz\ry\t', 'Copy 1')
        self.wait_for('L*')

    def snapshot(self):
        return {p.relative_to(self.cwd): (p.stat().st_ino, p.stat().st_mode,
                                         p.read_bytes() if p.is_file() else None)
                for p in self.cwd.rglob('*')}

    def resize(self, cols, rows):
        termios.tcsetwinsize(self.slave, (rows, cols))

    def intact(self):
        self.finish(b'\x03')  # process queued keys, then check tty restoration
        self.assertEqual(self.snapshot(), self.before, self.screen())

    def test_queued_filename(self):
        self.stage()
        self.send(b'a', 'New file: ▏')
        self.resize(96, 12)
        self.send(b'mp')  # one write, no Enter or Escape
        self.intact()
        view = self.screen()
        self.assertTrue('Input cancelled' in view or 'New file: mp' in view, view)

    def test_compact_filename(self):
        self.stage()
        self.send(b':new file\r', 'New file: ▏')
        self.resize(27, 5)
        self.wait_for('resize or q')
        self.send(b'm')
        self.resize(100, 14)
        self.wait_for('Copy 1')
        self.send(b'p')
        self.intact()
        self.assertIn('Input cancelled', self.screen())

    def test_stable_and_intentional_paste(self):
        self.stage()
        self.send(b'amp', 'New file: mp▏')
        self.assertEqual(self.snapshot(), self.before)
        self.send(integration.ESC, ': commands')
        self.send(b'p', 'Copied 1/1')
        self.finish()
        copied = self.cwd / 'parcel'
        self.assertEqual(copied.read_bytes(), self.parcel.read_bytes())
        self.assertFalse(os.path.samefile(copied, self.parcel))
        after = self.snapshot()
        del after[copied.relative_to(self.cwd)]
        self.assertEqual(after, self.before)

    def stale_input(self, keys, label):
        self.stage()
        self.send(keys, label)
        self.resize(96, 12)
        self.send(b'mp')
        self.intact()

    def test_folder(self):
        self.stale_input(b'A', 'New folder:')

    def test_rename(self):
        self.stale_input(b'R', 'Rename to:')

    def test_jump(self):
        self.stale_input(b'g', 'Go to:')

    def test_filter(self):
        self.stale_input(b'/', 'Filter:')

    def test_command_query(self):
        self.stale_input(b':co', 'Search: co')

    def test_help_query(self):
        self.stale_input(b'?/co', 'Search: co')

    def test_picker(self):
        self.stale_input(b';', 'Quick pick')

    def test_compare(self):
        self.stale_input(b'=', 'Compare')

    def test_glob(self):
        self.stale_input(b'm', 'Mark by glob')

    def test_batch_edit(self):
        self.stale_input(b'M', 'Batch rename')

    def resized_modal(self, keys, label, suffix):
        # Force the other ordering: a real resize redraw beats the first key.
        self.stage(controlling=True)
        self.send(keys, label)
        self.output.clear()
        self.resize(96, 12)
        # A reflow clears the terminal even if the previous mode survives.
        for _ in range(60):
            self.pump()
            if 'Input cancelled' in self.screen() or label in self.screen():
                break
        self.assertTrue('Input cancelled' in self.screen() or label in self.screen(), self.screen())
        self.send(suffix)
        self.intact()
        self.assertIn('Input cancelled', self.screen())

    def test_filename_resize_before_input(self):
        self.resized_modal(b'a', 'New file:', b'mp\r')

    def test_compare_resize_before_input(self):
        self.resized_modal(b'=', 'Compare', b'mp')

    def test_help_resize_before_input(self):
        self.resized_modal(b'?', 'Shortcuts', b'mp')

    def test_palette_resize_before_input(self):
        self.resized_modal(b':paste', 'Search: paste', b'\r')

    def test_theme_resize_before_input(self):
        self.resized_modal(b':themes\r', 'Preview: harbor', b'paper\rmp')
        self.assertFalse((self.home / 'CONFIG' / 'fsx' / 'theme').exists())

    def test_stale_theme_opener(self):
        self.stage()
        self.resize(27, 5)
        self.wait_for('resize or q')
        self.send(b'T')
        for _ in range(10):
            self.pump()
        self.resize(96, 12)
        self.wait_for('Copy 1')
        self.send(b'paper\rmp')
        self.intact()
        self.assertFalse((self.home / 'CONFIG' / 'fsx' / 'theme').exists())

    def test_lost_opener(self):
        self.stage()
        self.resize(98, 14)
        self.send(b'ap')
        self.intact()

    def test_repeated_resize_and_escape(self):
        self.stage()
        self.send(b'a', 'New file: ▏')
        for cols in (27, 24):
            self.resize(cols, 5)
            self.wait_for('resize or q')
            self.send(b'\r')
            self.resize(100, 14)
            self.wait_for('Input cancelled')
            self.send(b'pp\raok\r\x1b[200~p\x1b[201~', 'Esc back')
        self.send(integration.ESC, ': commands')
        self.assertEqual(self.snapshot(), self.before)
        self.send(b'p', 'Copied 1/1')
        self.finish()
        self.assertEqual((self.cwd / 'parcel').read_bytes(), self.parcel.read_bytes())

    def test_compact_opener(self):
        self.stage()
        self.resize(27, 5)
        self.wait_for('resize or q')
        self.send(b':')
        self.resize(100, 14)
        self.wait_for('Copy 1')
        self.send(b'p')
        self.intact()

    def test_compact_command_never_arms_new_file(self):
        self.stage()
        self.send(b':trash', 'Search: trash')
        self.resize(27, 5)
        self.wait_for('resize or q')
        self.send(b'\r')
        self.resize(100, 14)
        self.wait_for('Copy 1')
        self.send(b'aok\rp')
        self.intact()

    def test_resize_with_bracketed_paste_in_edit(self):
        self.stage()
        self.send(b'M', 'Batch rename')
        self.resize(96, 12)
        self.send(b'\x1b[200~anything\x1b[201~p')
        self.intact()

    def test_compact_palette_then_second_interruption(self):
        self.stage()
        self.send(b':trash', 'Search: trash')
        self.resize(27, 5)
        self.wait_for('resize or q')
        self.send(b'\r')
        self.resize(100, 14)
        self.wait_for('Copy 1')
        self.send(integration.ESC, ': commands')
        self.send(b'a', 'New file: ▏')
        self.resize(95, 14)
        self.send(b'mp')
        self.intact()


if __name__ == '__main__':
    unittest.main()
