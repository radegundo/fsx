"""Navigation PTYs. Run: python3 -B tests/navigation.py /absolute/path/to/fsx."""
import fcntl
import os
import struct
import termios
import unittest

import terminal_safety as pty


class Navigation(unittest.TestCase):

    def setUp(self):
        pty.TerminalSafety.setUp(self)
        self.config = self.base / 'settings'
        self.store = self.config / 'fsx' / 'bookmarks'

    def drive(self, keys, **options):
        env = {'XDG_CONFIG_HOME': str(self.config), **options.pop('env', {})}
        return pty.TerminalSafety.drive(self, keys, env=env, **options)

    def screen(self, keys, **options):
        return pty.screen_rows(self.drive(keys, **options))

    def sub(self, name='aaa'):
        path = self.folder / name
        path.mkdir()
        return path

    @staticmethod
    def resize(rows, cols):
        def apply(fd):
            fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
        return apply

    def test_tab_independent_directory(self):
        sub = self.folder / 'aaa'
        sub.mkdir()
        self.drive(b'tl[ahere\r]athere\rq')
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), ['aaa', 'here', 'note'])
        self.assertEqual(list(sub.iterdir()), [sub / 'there'])
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_tab_wrap_close_and_limit(self):
        sub = self.sub()
        rows = self.screen(b'tl]afirst\r[asecond\rwwq')
        self.assertIn('Only tab', rows[22])
        self.assertTrue((sub / 'second').is_file())
        self.assertTrue((self.folder / 'first').is_file())
        rows = self.screen(b't' * 12 + b'q')
        self.assertIn('[12/12]', rows[0])
        self.assertIn('tab limit', rows[22])

    def test_tab_view_options_and_cursor(self):
        (self.folder / 'zzz').write_bytes(b'z' * 12)
        (self.folder / '.noted').write_bytes(b'hidden')
        rows = self.screen(b't.s/not\rj[q')
        self.assertIn('[1/2]', rows[0])
        self.assertIn('Name', rows[1])
        self.assertNotIn('.noted', rows[2])
        self.assertIn('marked · note', rows[22])
        rows = self.screen(b't.s/not\rj[]q')
        self.assertIn('Size', rows[1])
        self.assertIn('all', rows[1])
        self.assertIn('/not', rows[1])
        self.assertIn('marked · .noted', rows[22])

    def test_split_swap_hide_and_resume(self):
        sub = self.sub()
        (sub / 'inner').write_bytes(b'contents')
        rows = self.screen(b'\\\tlbsq')
        self.assertIn('L*', rows[0])
        self.assertIn('/aaa', rows[1][:50])
        self.assertIn('/folder', rows[1][50:])
        self.assertIn('inner', rows[3][:50])
        self.assertIn('aaa/', rows[3][50:])
        self.drive(b'\\\tl\\aone\r\\\tatwo\rq')
        self.assertTrue((sub / 'one').is_file())
        self.assertTrue((self.folder / 'two').is_file())

    def test_split_survives_tab_roundtrip(self):
        sub = self.sub()
        self.drive(b'\\\tltahere\rhw\taright\rq')
        self.assertTrue((sub / 'here').exists())
        self.assertTrue((self.folder / 'right').exists())

    def test_split_narrow_and_resize(self):
        sub = self.sub()
        rows = self.screen(b'\\\tlq', cols=30)
        self.assertIn('R* solo', rows[0])
        self.assertIn('/aaa', rows[0])
        rows = self.screen((b'\\\tl', self.resize(12, 32), b'aone\r\tatwo\r',
                            self.resize(18, 96), b'q'))
        self.assertTrue((sub / 'one').exists())
        self.assertTrue((self.folder / 'two').exists())
        self.assertIn('L*', rows[0])
        self.assertIn('/aaa', rows[1][48:])

    def test_split_min_height_still_shows_row(self):
        rows = self.screen(b'\\q', rows=6)
        self.assertIn('note', rows[2])

    def test_split_filters_sorts_and_marks(self):
        (self.folder / 'zz').write_bytes(b'z' * 50)
        rows = self.screen(b'\\s\x1b[H \t/zz\r\tq')
        self.assertIn('Size', rows[2][:50])
        self.assertIn('Name', rows[2][50:])
        self.assertIn('/zz', rows[2][50:])
        self.assertIn('1 marked · note', rows[22])
        self.assertIn('* zz', rows[3])

    def test_marked_copy_across_split(self):
        dest = self.sub('zz')
        (self.folder / 'other').write_bytes(b'next')
        self.drive(b'\\  \tkl\ty\tpq')
        for path, data in [(self.note, b'keep me'), (self.folder / 'other', b'next')]:
            self.assertEqual(path.read_bytes(), data)
            self.assertEqual((dest / path.name).read_bytes(), data)
        self.assertEqual(len(list(dest.iterdir())), 2)

    def test_move_across_split_and_peer_reload(self):
        dest = self.sub('zz')
        rows = self.screen(b'\\x\tjlpq')
        self.assertEqual(list(self.folder.iterdir()), [dest])
        self.assertEqual((dest / 'note').read_bytes(), b'keep me')
        self.assertIn('Moved 1/1', rows[22])
        self.assertNotIn('note', rows[3][:50])
        self.assertIn('note', rows[3][50:])

    def test_collision_cross_tab_retry_after_close(self):
        dest = self.sub('zz')
        (dest / 'note').write_bytes(b'original')
        alt = self.sub('yy')
        self.drive(b'txwklphgyy\rpq')
        self.assertEqual((dest / 'note').read_bytes(), b'original')
        self.assertEqual((alt / 'note').read_bytes(), b'keep me')
        self.assertFalse(self.note.exists())

    def test_changed_parked_mark_no_retarget(self):
        dest = self.sub('zz')
        sibling = self.folder / 'second'
        sibling.write_bytes(b'untouched')

        def replace(_):
            self.note.rename(self.folder / 'saved')
            self.note.write_bytes(b'replacement')

        self.drive((b'\\ \tkl', replace, b'\tx\tpq'))
        self.assertEqual(self.note.read_bytes(), b'replacement')
        self.assertEqual((self.folder / 'saved').read_bytes(), b'keep me')
        self.assertEqual(list(dest.iterdir()), [])
        self.assertEqual(sibling.read_bytes(), b'untouched')

    def test_stale_focus_rejected_even_after_two_returns(self):
        def replace(_):
            self.note.rename(self.folder / 'saved')
            self.note.write_bytes(b'replacement')
        self.drive((b't', replace, b'[][Rzz\rq'))
        self.assertEqual(self.note.read_bytes(), b'replacement')
        self.assertFalse((self.folder / 'zz').exists())

    def test_changed_clipboard_source_parent(self):
        dest = self.sub('zz')
        src = self.sub()
        # Two hard links with identical dev/ino/ctime; only the parent changes.
        replacement = self.sub('bb')
        (src / 'file').write_bytes(b'data')
        os.link(src / 'file', replacement / 'file')

        def swap(_):
            src.rename(self.folder / 'saved')
            replacement.rename(src)

        self.drive((b'\\lx\tkl', swap, b'pq'))
        self.assertEqual((src / 'file').read_bytes(), b'data')
        self.assertEqual((self.folder / 'saved/file').read_bytes(), b'data')
        self.assertEqual(list(dest.iterdir()), [])

    def test_replaced_or_missing_peer_is_not_a_paste_target(self):
        dest = self.sub('zz')

        def swap(_):
            dest.rename(self.folder / 'saved')
            dest.mkdir()

        self.drive((b'\\\tjl\tx', swap, b'\tpaunsafe\rq'))
        self.assertEqual(self.note.read_bytes(), b'keep me')
        self.assertEqual(list(dest.iterdir()), [])
        self.assertFalse((self.folder / 'unsafe').exists())
        rows = self.screen((b'\\\tkl\t', lambda _: dest.rmdir(), b'\tq'))
        self.assertIn('Unavailable', rows[22])

    def test_view_commands_do_not_adopt_replaced_destination(self):
        dest = self.sub('zz')

        def replace(_):
            dest.rename(self.folder / 'saved')
            dest.mkdir()

        self.drive((b'\\\tjl\tx', replace, b'\ts./any\rpq'))
        self.assertEqual(self.note.read_bytes(), b'keep me')
        self.assertEqual(list(dest.iterdir()), [])

    def test_history_back_forward_branch_and_failed_jump(self):
        a = self.sub()
        z = self.sub('zzz')
        self.drive(b'l-gmissing\r+ain-a\r-gzzz\r+ain-z\rq')
        self.assertTrue((a / 'in-a').exists())
        self.assertTrue((z / 'in-z').exists())
        self.assertFalse((a / 'in-z').exists())

    def test_history_filter_sort_and_focus(self):
        self.sub()
        rows = self.screen(b's/aaa\rl-q')
        self.assertIn('Size', rows[1])
        self.assertIn('/aaa', rows[1])
        self.assertIn('marked · aaa', rows[22])

    def test_pane_and_tab_histories_are_private(self):
        a = self.sub()
        z = self.sub('zzz')
        self.drive(b'\\l\tkl-\t-+t-ain-a\rw\t+ain-z\rq')
        self.assertTrue((a / 'in-a').exists())
        self.assertTrue((z / 'in-z').exists())
        self.assertFalse(self.config.exists())

    def test_history_replacement_fails_in_place(self):
        sub = self.sub()

        def swap(_):
            sub.rename(self.folder / 'old')
            sub.mkdir()

        rows = self.screen((b'lh', swap, b'-q'))
        self.assertIn('changed', rows[22])
        self.assertTrue(rows[0].rstrip().endswith('/folder'))

    def test_modal_and_modified_keys_never_bookmark(self):
        sequences = [b'?BDb', b'/bBtw-+[]\\\r', b'bBtw+[]\\q', b'\x1bB',
                     b'\x1b[66;1:2u', b'\x1b[200~B\x1b[201~']
        for i, sequence in enumerate(sequences):
            with self.subTest(sequence=sequence):
                rows = self.screen(sequence + b'a' + str(i).encode() + b'\rq')
                self.assertTrue((self.folder / str(i)).exists())
                self.assertNotIn('L*', rows[0])
                self.assertFalse(self.config.exists())

    def test_peer_marks_are_visible_but_independent(self):
        rows = self.screen(b'\\ \tq')
        self.assertIn('* note', rows[3][:50])
        self.assertNotIn('* note', rows[3][50:])
        self.assertIn('0 marked', rows[22])

    def test_history_bound(self):
        path = self.folder
        for _ in range(18):
            path = path / 'aa'
            path.mkdir()
        self.drive(b'l' * 18 + b'-' * 18 + b'ahere\rq')
        self.assertTrue((self.folder / 'aa/aa/here').is_file())
        self.assertFalse((self.folder / 'here').exists())
        self.assertFalse(self.config.exists())

    def test_clipboard_entry_replaced_after_cut(self):
        dest = self.sub('zz')

        def replace(_):
            self.note.rename(self.folder / 'saved')
            self.note.write_bytes(b'new')

        self.drive((b'\\x\tjl', replace, b'pq'))
        self.assertEqual(self.note.read_bytes(), b'new')
        self.assertEqual((self.folder / 'saved').read_bytes(), b'keep me')
        self.assertEqual(list(dest.iterdir()), [])

    def test_bookmark_busy_and_count_limit(self):
        self.drive(b'Bq')
        saved = self.store.read_bytes()
        fd = os.open(self.store.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.drive(b'bdyq')
            self.assertEqual(self.store.read_bytes(), saved)
        finally:
            os.close(fd)
        header = b'FSX-PLACES-1\0'
        data = header + b''.join(bytes(16) + os.fsencode(self.base / str(i)) + b'\0'
                                for i in range(128))
        self.store.write_bytes(data)
        self.assertIn('Error', self.screen(b'Bq')[22])
        self.assertEqual(self.store.read_bytes(), data)

    def test_bookmark_duplicate_recall_and_removal(self):
        dest = self.sub()
        rows = self.screen(b'BlBBq')
        self.assertIn('already bookmarked', rows[22])
        saved = self.store.read_bytes()
        self.assertEqual(self.store.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.store.parent.stat().st_mode & 0o777, 0o700)
        self.assertEqual(saved.count(os.fsencode(dest) + b'\0'), 1)
        self.drive(b'bj\rahere\r-aat-home\rq')
        self.assertTrue((dest / 'here').exists())
        self.assertTrue((self.folder / 'at-home').exists())
        self.drive(b'bjdyq')
        self.assertNotIn(os.fsencode(dest), self.store.read_bytes())
        self.drive(b'lb\rahome\rq')
        self.assertTrue((self.folder / 'home').exists())
        self.assertTrue(dest.is_dir())

    def test_bookmark_invalid_bytes_and_control_roundtrip(self):
        dest = self.sub(os.fsdecode(b'aa\xff\n\x1b[2J'))
        self.drive(b'lBq')
        self.assertIn(os.fsencode(dest), self.store.read_bytes())
        rows = self.screen(b'b\raexact\rq')
        self.assertIn(r'aa\xff\n\u{1b}[2J', rows[0])
        self.assertTrue((dest / 'exact').is_file())
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_bookmark_symlink_canonical_and_retarget_blocked(self):
        dest = self.sub('zz')
        link = self.folder / 'aaa'
        link.symlink_to(dest)
        self.drive(b'lBq')
        self.assertIn(os.fsencode(dest), self.store.read_bytes())
        dest.rename(self.folder / 'old')
        dest.symlink_to(self.folder / 'old')
        rows = self.screen(b'b\rq')
        self.assertIn('changed', rows[22])
        self.assertTrue(rows[0].rstrip().endswith('/folder'))
        dest.unlink()
        dest.mkdir()
        self.assertIn('changed', self.screen(b'b\rq')[22])
        dest.rmdir()
        self.assertIn('Error', self.screen(b'b\rq')[22])

    def test_bookmark_confirm_cancels(self):
        # Exceed the one available 26-column review row even with a short TMPDIR.
        self.sub('a' * 30)
        self.drive(b'lBq')
        saved = self.store.read_bytes()
        for keys in [(b'bd\x1b', b'q'), b'bd\rq', b'bd\x1b[121;1:2uq',
                     b'bd\x1b[200~y\x1b[201~q', (b'bd', self.resize(20, 84), b'yq')]:
            with self.subTest(keys=keys):
                self.drive(keys)
                self.assertEqual(self.store.read_bytes(), saved)
        self.drive(b'bdyq', rows=6, cols=28)
        self.assertEqual(self.store.read_bytes(), saved)

    def test_bookmark_stale_removal(self):
        self.drive(b'Bq')
        saved = self.store.read_bytes()

        def replace(_):
            self.store.rename(self.base / 'saved')
            self.store.write_bytes(saved)
            self.store.chmod(0o600)

        rows = self.screen((b'bd', replace, b'yq'))
        self.assertIn('changed', rows[22])
        self.assertEqual(self.store.read_bytes(), saved)

    def test_bookmark_malformed_and_oversize_untouched(self):
        self.store.parent.mkdir(parents=True, mode=0o700)
        header = b'FSX-PLACES-1\0'
        for data in [b'', b'not fsx', header + b'x' * 16 + b'/../a\0',
                     header + b'x' * 16 + b'/no-nul', b'x' * 65537]:
            with self.subTest(length=len(data)):
                self.store.write_bytes(data)
                self.store.chmod(0o600)
                rows = self.screen((b'b\x1b', b'Bq'))
                self.assertIn('Error', rows[22])
                self.assertEqual(self.store.read_bytes(), data)
                self.assertEqual(list(self.store.parent.iterdir()), [self.store])

    def test_bookmark_config_paths_and_symlinks(self):
        self.drive(b'Bq', env={'XDG_CONFIG_HOME': 'relative'})
        self.assertFalse((self.folder / 'relative').exists())
        target = self.base / 'outside-dir'
        target.mkdir()
        self.config.symlink_to(target)
        self.drive(b'Bq')
        self.assertEqual(list(target.iterdir()), [])
        self.config.unlink()
        self.config.mkdir()
        self.store.parent.symlink_to(target)
        self.drive(b'Bq')
        self.assertEqual(list(target.iterdir()), [])
        self.store.parent.unlink()
        self.store.parent.mkdir(mode=0o700)
        self.store.symlink_to(self.other)
        self.drive(b'Bq')
        self.assertTrue(self.store.is_symlink())
        self.assertEqual(self.other.read_bytes(), b'different contents')

    def test_bookmark_special_hardlink_modes_and_stage_collision(self):
        self.store.parent.mkdir(parents=True, mode=0o700)
        os.mkfifo(self.store)
        self.drive((b'b\x1b', b'Bq'))
        self.store.unlink()
        self.drive(b'Bq')
        saved = self.store.read_bytes()
        self.sub()
        hard = self.base / 'second'
        os.link(self.store, hard)
        self.drive(b'lBq')
        self.assertEqual(hard.stat().st_nlink, 2)
        hard.unlink()
        self.store.chmod(0o644)
        self.drive(b'lBq')
        self.assertEqual(self.store.read_bytes(), saved)
        self.store.chmod(0o600)
        stage = self.store.with_name('.bookmarks.new')
        stage.write_bytes(b'sentinel')
        self.drive(b'lBq')
        self.assertEqual(stage.read_bytes(), b'sentinel')
        self.assertEqual(self.store.read_bytes(), saved)

    def test_bookmark_home_fallback(self):
        pty.TerminalSafety.drive(self, b'Bq')
        self.assertIn(os.fsencode(self.folder), (self.base / '.config/fsx/bookmarks').read_bytes())
        self.assertFalse(self.config.exists())


if __name__ == '__main__':
    unittest.main(verbosity=2)
