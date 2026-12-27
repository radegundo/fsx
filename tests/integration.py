"""Cross-workflow Linux PTYs. Run with the path to the executable."""
import os
import pty
import subprocess
import termios
import unittest

import transfers

ESC = b'\x1b[27u'


class Workflows(unittest.TestCase):
    # Same disposable fixtures, screen replay and tty restoration as transfer tests.
    setUp = transfers.Transfers.setUp
    cleanup_process = transfers.Transfers.cleanup_process
    pump = transfers.Transfers.pump
    screen = transfers.Transfers.screen
    wait_for = transfers.Transfers.wait_for
    send = transfers.Transfers.send
    finish = transfers.Transfers.finish

    def start(self, *args, width=120):
        self.master, self.slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, self.slave)
        self.initial = termios.tcgetattr(self.slave)
        termios.tcsetwinsize(self.slave, (24, width))
        env = dict(PATH=os.defpath, HOME=str(self.home), LANG='C.UTF-8',
                   TERM='xterm-256color', VISUAL='no-editor')
        for key in ('DATA', 'CACHE', 'CONFIG', 'STATE'):
            env[f'XDG_{key}_HOME'] = str(self.home / key)
        self.proc = subprocess.Popen([transfers.BINARY, *args], cwd=self.cwd, env=env,
                                     stdin=self.slave, stdout=self.slave, stderr=self.slave)
        self.addCleanup(self.cleanup_process)
        self.output = bytearray()
        self.wait_for('FSX')

    def test_select_tabs_split_and_checked_paste(self):
        chosen = self.cwd / '.chosen'
        chosen.write_bytes(b'correct')
        self.start('--select', chosen)
        self.send(b':t\r', '[2/2]')
        self.send(b':[\r', '[1/2]')
        self.send(b':]\r', '[2/2]')
        self.send(b':w\r:\\\r', 'L*')
        self.send(b'y:Tab\rgz\r:P\r', 'y run')
        self.wait_for('".chosen"')
        self.send(b'y', 'Copied 1/1')
        self.send(b':J\r', 'Transfer history')
        self.finish(ESC + b'q')
        self.assertEqual((self.z / '.chosen').read_bytes(), chosen.read_bytes())
        self.assertEqual(list(self.z.iterdir()), [self.z / '.chosen'])

    def test_find_reveal_view_history_and_peer(self):
        (self.z / 'needle').write_text('hit this')
        self.start()
        self.send(b'\\\t:f\rneedle\t', 'Done · 1 hit')
        self.send(b'\r:V\r', 'Viewer')
        self.wait_for('hit this')
        self.send(ESC + b':I\r', 'Properties')
        self.send(ESC + b':-\r:F\rhit', 'Done · 1 hit')
        self.send(ESC + b':+\r', 'marked · needle')
        self.send(b'\tj:z\r', 'Total: 8 bytes')
        self.finish(ESC + b'aon-left\rq')
        self.assertTrue((self.cwd / 'on-left').is_file())
        self.assertEqual(list(self.z.iterdir()), [self.z / 'needle'])

    def test_places_swap_and_jump_completion(self):
        self.start()
        self.send(b'\\\tgz\t\r:B\r', 'Bookmarked')
        self.send(b':b\rs', 'Panes swapped')
        self.send(b'\t:b\r\r', 'No visible entries')
        self.finish(b'aarrival\rq')
        self.assertTrue((self.z / 'arrival').is_file())
        self.assertFalse((self.cwd / 'arrival').exists())

    def test_range_rename_undo_collision_across_tabs(self):
        b = self.cwd / 'b'
        os.link(self.a, b)
        self.start()
        self.send(b':*\r:i\r:v\rj\r', '2 marked')
        self.send(b':M\rp-\r', 'y confirm')
        self.send(b'y', 'Renamed 2/2')
        self.send(b'tgz\r:U\r', 'wrong or changed directory')
        self.a.write_bytes(b'intruder')
        self.send(b'[:U\r', 'occupied')
        self.assertTrue((self.cwd / 'p-a').samefile(self.cwd / 'p-b'))
        self.a.rename(self.cwd / 'guard')
        self.send(b'r:U\r', 'y confirm')
        self.send(b'y', 'Undone 2/2')
        self.finish()
        self.assertTrue(self.a.samefile(b))
        self.assertEqual(b.read_bytes(), b'original')
        self.assertEqual((self.cwd / 'guard').read_bytes(), b'intruder')

    def test_staged_alias_refusal_then_legacy_move(self):
        os.link(self.a, self.cwd / 'b')
        self.start()
        self.send(b':m\ra\r', '1 matched')
        self.send(b'j x\\\tgz\r:P\r', 'hard-link aliases')
        self.assertEqual(list(self.z.iterdir()), [])
        self.send(b':paste\r', 'Moved 2/2')
        self.finish()
        self.assertTrue((self.z / 'a').samefile(self.z / 'b'))
        self.assertEqual(list(self.cwd.iterdir()), [self.z])

    def test_duplicate_then_cancel_and_resolve_conflicts(self):
        self.start()
        self.send(b':C\r', 'y run')
        self.send(b'y', '1/1')
        for name in ('a', 'a-copy'):
            (self.z / name).write_bytes(b'guard')
        self.send(b'rma*\rytgz\rP', 'CONFLICT')
        self.send(ESC, 'Cancelled before transfer')
        self.send(b'[', '[1/2]')
        self.send(b']P', 'CONFLICT')
        self.send(b'sb', 'y run')
        self.send(b'y', 'Copied 1/1')
        self.finish()
        for name in ('a', 'a-copy'):
            self.assertEqual((self.z / name).read_bytes(), b'guard')
            self.assertEqual((self.cwd / name).read_bytes(), b'original')
        self.assertEqual((self.z / 'a-copy-copy').read_bytes(), b'original')

    def test_staged_before_rename_never_moves_replacement(self):
        self.start()
        self.send(b'x\\Mnew-\ry', 'Renamed 1/1')
        self.a.write_bytes(b'replacement')
        self.send(b'\tgz\rP', 'changed')
        self.finish()
        self.assertEqual(list(self.z.iterdir()), [])
        self.assertEqual(self.a.read_bytes(), b'replacement')
        self.assertEqual((self.cwd / 'new-a').read_bytes(), b'original')

    def test_palette_trash_clipped_in_split(self):
        name = 'لا' * 18
        self.a.rename(self.cwd / (name + 'ALFA'))
        (self.cwd / (name + 'ZETA')).write_bytes(b'second')
        self.start(width=28)
        self.send(b'\\:*\r:trash\r', 'Blocked')
        self.finish(b'yq')
        self.assertEqual((self.cwd / (name + 'ALFA')).read_bytes(), b'original')
        self.assertEqual((self.cwd / (name + 'ZETA')).read_bytes(), b'second')
        self.assertTrue(self.z.is_dir())

    def test_palette_trash_paste_cancel_then_linked_batch(self):
        os.link(self.a, self.cwd / 'b')
        self.start()
        self.send(b'\\  :trash\r', 'y confirm')
        self.send(b'\x1b[200~y\x1b[201~', 'Trash cancelled')
        self.assertTrue(self.a.samefile(self.cwd / 'b'))
        self.send(b':trash\ry', 'Trashed 2/2')
        self.finish()
        trash = self.home / 'DATA/Trash/files'
        self.assertTrue((trash / 'a').samefile(trash / 'b'))
        self.assertEqual(list(self.cwd.iterdir()), [self.z])

    def test_inactive_focus_change_keeps_marks_without_fallback(self):
        second = self.cwd / 'b'
        second.write_bytes(b'old')
        self.start()
        self.send(b' t', '[2/2]')
        second.rename(self.cwd / 'saved')
        second.write_bytes(b'new')
        self.send(b'[', 'Entry changed')
        self.send(b':copy\r', 'Copy 1')
        self.send(b'gz\rp', 'Copied 1/1')
        self.finish()
        self.assertEqual(list(self.z.iterdir()), [self.z / 'a'])
        self.assertEqual((self.z / 'a').read_bytes(), b'original')
        self.assertEqual(second.read_bytes(), b'new')

    def test_stale_find_retry_no_failed_history_hop(self):
        result = self.z / 'match'
        result.write_bytes(b'first')
        self.start()
        self.send(b'\\\tfmatch', 'Done · 1 hit')
        result.rename(self.z / 'saved')
        result.write_bytes(b'replacement')
        self.send(b'\r', 'Stale hit')
        self.send(b'\x1b[15~', 'Done · 1 hit')
        self.send(b'\r', 'marked · match')
        self.send(b'--', 'No more history')
        self.finish(b'aafter\rq')
        self.assertTrue((self.cwd / 'after').is_file())
        self.assertEqual(result.read_bytes(), b'replacement')
        self.assertEqual((self.z / 'saved').read_bytes(), b'first')

    def test_rename_review_repeat_and_raw_prompt_isolation(self):
        self.start()
        self.send(b'\\:M\r:f\t:D\r', 'y confirm')
        self.send(b'\x1b[121;1:2u', 'Cancelled')
        self.send(b':new file\r:DyPz\r', 'Created')
        self.finish()
        self.assertEqual(self.a.read_bytes(), b'original')
        self.assertEqual((self.cwd / ':DyPz').read_bytes(), b'')
        self.assertFalse((self.cwd / ':fa:D').exists())

    def test_split_pages_use_inner_list_height(self):
        for i in range(30):
            (self.cwd / f'b{i:02}').touch()
        self.start()
        self.send(b'\\:page down\r', '19/32')
        self.finish(b'Rpage\rq')
        self.assertFalse((self.cwd / 'b17').exists())
        self.assertEqual((self.cwd / 'page').read_bytes(), b'')

    def test_review_destination_replaced_then_reselect(self):
        self.start()
        self.send(b'xtgz\r:P\r', 'y run')
        self.z.rename(self.cwd / 'past')
        self.z.mkdir()
        self.send(b'y', 'directory changed')
        self.assertEqual(list(self.z.iterdir()), [])
        self.assertEqual(list((self.cwd / 'past').iterdir()), [])
        self.assertEqual(self.a.read_bytes(), b'original')
        self.send(b'rP', 'y run')
        self.send(b'y', 'Moved 1/1')
        self.finish()
        self.assertEqual((self.z / 'a').read_bytes(), b'original')
        self.assertFalse(self.a.exists())

    def test_split_review_never_passes_keys_to_background(self):
        self.start()
        self.send(b'\\y\tgz\rP', 'y run')
        self.send(b'\x1b[200~y\tDiax\r\x1b[201~', 'Cancelled before transfer')
        self.send(b'\t', 'L*')
        self.finish(b'aafter\rq')
        self.assertEqual(list(self.z.iterdir()), [])
        self.assertTrue((self.cwd / 'after').is_file())
        self.assertEqual(self.a.read_bytes(), b'original')


if __name__ == '__main__':
    unittest.main(verbosity=2)
