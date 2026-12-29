"""Linux PTY regressions: python3 -B tests/commands.py /absolute/path/to/fsx."""
import fcntl
import os
import struct
import termios
import unittest

import terminal_safety as pty  # consumes the executable argument, not unittest flags

ESC = b'\x1b[27u'
STOP = b'\x03'
LEFT, HOME, END, DELETE = b'\x1b[D', b'\x1b[H', b'\x1b[F', b'\x1b[3~'
PGUP, PGDN = b'\x1b[5~', b'\x1b[6~'


def resize(rows, cols):
    return lambda fd: fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))


class Commands(unittest.TestCase):
    setUp = pty.TerminalSafety.setUp

    def screen(self, keys, *more, rows=12, cols=80, path=None):
        # Never launch a real editor or opener, even on a broken build.
        output = pty.TerminalSafety.drive(self, (keys, *more, STOP), rows, cols, {
            'PATH': path or str(self.base), 'VISUAL': 'no-editor',
            'XDG_CONFIG_HOME': str(self.base / 'config'),
            'XDG_CACHE_HOME': str(self.base / 'cache'),
            'XDG_STATE_HOME': str(self.base / 'state'),
        })
        return '\n'.join(pty.screen_rows(output).values())

    def intact(self):
        self.assertEqual(self.note.read_bytes(), b'keep me')
        self.assertEqual(self.other.read_bytes(), b'different contents')

    def test_palette_create(self):
        self.screen(b':new file\rfresh\r')
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), ['fresh', 'note'])
        self.assertEqual((self.folder / 'fresh').read_bytes(), b'')
        self.intact()

    def test_edit_multibyte(self):
        self.screen(b'a' + '界🙂x'.encode() + LEFT + DELETE + LEFT + b'Z' + HOME +
                    b'X' + END + b'\x7f' + 'é'.encode() + b'\r')
        self.assertEqual((self.folder / 'X界Zé').read_bytes(), b'')
        self.intact()

    def test_jump_tab(self):
        child = self.folder / 'my docs' / '東京'
        child.mkdir(parents=True)
        (self.folder / 'my file').touch()
        self.screen(b'gmy\t' + '東'.encode() + b'\t\rafresh\r')
        self.assertTrue((child / 'fresh').is_file())
        self.assertFalse((self.folder / 'fresh').exists())
        self.intact()

    def test_direct_control(self):
        self.screen(b'afresh\r')
        self.assertTrue((self.folder / 'fresh').is_file())
        self.intact()

    def test_help_search_read_only(self):
        for prefix, title in [(b'?/', 'Shortcuts'), (b':', 'Commands')]:
            view = self.screen(prefix + b'tRaSh', cols=28, rows=6)
            self.assertIn(title, view)
            self.assertIn('D  Trash', view)
            self.assertIn('y confirms', view)
        self.screen(b'?/trash\ry', path=os.defpath)
        self.intact()

    def test_help_scroll_and_exit(self):
        self.assertIn('Page down', self.screen(b'?jj' + PGDN * 12, cols=38, rows=7))
        self.screen(b'?jkqafresh\r')
        self.assertTrue((self.folder / 'fresh').is_file())
        self.intact()

    def test_search_navigation_and_correction(self):
        self.screen(b':neww' + LEFT + DELETE + b'\x1b[B\rspace here\r')
        self.assertTrue((self.folder / 'space here').is_dir())
        self.intact()

    def test_empty_commands_disabled(self):
        view = self.screen(b'/xyz\r:rename\r')
        self.assertIn('Commands', view)
        self.assertIn('No visible entries', view)
        view = self.screen(b':paste\r', cols=28, rows=6)
        self.assertIn('Clipboard empty', view)
        self.assertIn('Esc back', view)
        self.assertIn('Select a directory', self.screen(b':enter folder\r'))
        self.intact()

    def test_no_match_shell_text_never_runs(self):
        view = self.screen(b':;touch unexpected\r')
        self.assertIn('No matches', view)
        self.assertEqual(list(self.folder.iterdir()), [self.note])
        self.intact()

    def test_escape_and_modal_ownership(self):
        self.screen(b':trash' + ESC + b'a:Dy?' + ESC + b'?/new file' + ESC + b'Aok\r')
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), ['note', 'ok'])
        self.assertTrue((self.folder / 'ok').is_dir())
        self.intact()

    def test_paste_is_not_typing(self):
        self.screen(b':new\x1b[200~ folder\rwrong\r\x1b[201~ file\rright\r')
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), ['note', 'right'])
        self.intact()

    def test_browse_modifiers_and_repeat(self):
        for modified in (b'\x1b:', b'\x1b[58;5u', b'\x1b[58;1:2u', b'\x1b[63;3u',
                         b'\x1b[97;9u', b'\x1b[68;1:2u', b'\x1b[104;3u'):
            with self.subTest(key=modified):
                view = self.screen(modified + b'afresh\r')
                self.assertIn('Created fresh', view)
                (self.folder / 'fresh').unlink()
                self.intact()

    def test_modified_activation_does_not_dispatch(self):
        for key in (b'\x1b[13;2u', b'\x1b[13;5u', b'\x1b[13;3u', b'\x1b[13;1:2u'):
            with self.subTest(key=key):
                view = self.screen(b':new file' + key)
                self.assertIn('Commands', view)
                self.assertIn('New file: ', self.screen(b'aunwanted' + key))
                self.assertEqual(list(self.folder.iterdir()), [self.note])
                self.intact()

    def test_shortcut_case_and_alias(self):
        self.screen(b':A\rdocs\r:a\rexample\r')
        self.assertTrue((self.folder / 'docs').is_dir())
        self.assertEqual((self.folder / 'example').read_bytes(), b'')
        self.assertIn('Refresh', self.screen(b':F5'))
        self.intact()

    def test_copy_and_paste_through_checked_handlers(self):
        dest = self.folder / 'zz'
        dest.mkdir()
        (dest / 'guard').write_bytes(b'other')
        self.screen(b':copy\rj:enter folder\r:paste\r')
        self.assertEqual((dest / 'note').read_bytes(), b'keep me')
        self.assertEqual((dest / 'guard').read_bytes(), b'other')
        self.intact()

    def test_launch_exact_argv(self):
        opener = self.base / 'xdg-open'
        opener.write_text('#!/bin/sh\nprintf "%s" "$1" > "$HOME/arg"\n')
        opener.chmod(0o700)
        self.note = self.note.rename(self.folder / 'semi;touch extra')
        self.screen(b':open file\r')
        self.assertEqual((self.base / 'arg').read_text(), str(self.note))
        self.assertEqual(list(self.folder.iterdir()), [self.note])
        self.intact()

    def test_no_replace_rename(self):
        (self.folder / 'other').write_bytes(b'not mine')
        self.screen(b':rename\rother\r')
        self.assertEqual((self.folder / 'other').read_bytes(), b'not mine')
        self.intact()

    def test_stale_rename(self):
        def replace(_):
            self.note.rename(self.folder / 'saved')
            self.note.write_bytes(b'new')
        view = self.screen(b':rename\rwrong', replace, b'\r')
        self.assertIn('changed', view)
        self.assertFalse((self.folder / 'wrong').exists())
        self.assertEqual((self.folder / 'saved').read_bytes(), b'keep me')
        self.assertEqual(self.note.read_bytes(), b'new')

    def test_trash_review_visible_at_minimum(self):
        view = self.screen(b':trash\r', cols=28, rows=6)
        for text in ('Trash 1?', '"note"', 'y confirm', 'other: cancel'):
            self.assertIn(text, view)
        self.assertNotIn('Search:', view)
        self.intact()

    def test_trash_requires_fresh_plain_y(self):
        # Record even an attempted call, independent of GIO availability.
        gio = self.base / 'gio'
        gio.write_text('#!/bin/sh\n: > "$HOME/called"\nexit 1\n')
        gio.chmod(0o700)
        for cancel in (b'\r', ESC, b'Y', b'\x1b[121;3u', b'\x1b[121;1:2u',
                       b'\x1b[200~y\x1b[201~', resize(10, 52)):
            with self.subTest(cancel=cancel):
                self.screen(b':trash\r', cancel, b'y')
                self.assertFalse((self.base / 'called').exists())
                self.intact()
        self.screen(b':trash\ry')
        self.assertTrue((self.base / 'called').is_file())
        self.intact()

    def test_confirmation_does_not_fit(self):
        self.note = self.note.rename(self.folder / ('x' * 24))
        self.assertIn('Blocked', self.screen(b':trash\r', cols=28, rows=6))
        self.screen(b':trash\ry', cols=28, rows=6, path=os.defpath)
        self.intact()

    def test_marked_review_and_height(self):
        sibling = self.folder / 'zz'
        sibling.write_bytes(b'also keep')
        view = self.screen(b'  :trash\r', rows=7, cols=28)
        self.assertIn('Trash 2?', view)
        self.assertIn('"note"', view)
        self.assertIn('"zz"', view)
        self.screen(b'  :trash\ry', rows=6, cols=28, path=os.defpath)
        self.assertEqual(sibling.read_bytes(), b'also keep')
        self.intact()

    def test_recoverable_trash_from_palette(self):
        (self.folder / 'zz').write_bytes(b'sibling')
        self.screen(b':trash\ry', path=os.defpath)
        self.assertFalse(self.note.exists())
        self.assertEqual((self.base / 'share/Trash/files/note').read_bytes(), b'keep me')
        self.assertEqual((self.folder / 'zz').read_bytes(), b'sibling')
        self.assertEqual(self.other.read_bytes(), b'different contents')

    def test_prompt_clipping(self):
        name = b'abcdefghijklmnopqrstuvwxyz'
        end = self.screen(b'a' + name, rows=6, cols=28)
        self.assertIn('New file: …', end)
        self.assertIn('xyz▏', end)
        start = self.screen(b'a' + name + HOME, rows=6, cols=28)
        self.assertIn('New file: ▏abc', start)
        self.assertIn('…', start.splitlines()[-2])
        self.intact()

    def test_grapheme_and_right_arrow(self):
        self.screen('aA👩‍💻éZ'.encode() + HOME + b'\x1b[C' + DELETE + DELETE + b'\r')
        self.assertTrue((self.folder / 'AZ').is_file())
        self.intact()

    def test_tab_jump_only(self):
        (self.folder / 'example').mkdir()
        self.screen(b'aex\t\r')
        self.assertEqual((self.folder / 'ex').read_bytes(), b'')
        self.assertIn('No matching directory', self.screen(b'gabsent\t'))
        self.assertIn('Go to: ex▏', self.screen(b'gex' + b'\x1b[9;5u'))
        self.intact()

    def test_common_prefix_and_hidden(self):
        for d in ['workday', 'workshop', '.work']:
            (self.folder / d).mkdir()
        view = self.screen(b'gw\t')
        self.assertIn('2 matches', view)
        self.assertIn('Go to: work▏', view)
        self.screen(b'gw\ts\t\rahere\r')
        self.assertTrue((self.folder / 'workshop/here').is_file())
        self.assertEqual(list((self.folder / 'workday').iterdir()), [])
        self.screen(b'g.w\t\raok\r')
        self.assertTrue((self.folder / '.work/ok').is_file())
        self.intact()

    def test_absolute_completion_and_suffix(self):
        dest = self.folder / 'docs' / 'sub'
        dest.mkdir(parents=True)
        self.screen(b'g' + os.fsencode(self.folder / 'do') + b'/sub' + LEFT * 4 + b'\t\raok\r')
        self.assertTrue((dest / 'ok').is_file())
        self.intact()

    def test_completion_skips_links_controls_and_invalid_bytes(self):
        (self.folder / 'd-link').symlink_to(self.base)
        (self.folder / 'd\x1b[2J').mkdir()
        os.mkdir(os.fsencode(self.folder) + b'/d\xff')
        (self.folder / 'docs').mkdir()
        self.screen(b'gd\t\rahere\r')
        self.assertTrue((self.folder / 'docs/here').is_file())
        self.assertFalse((self.base / 'here').exists())
        self.assertTrue((self.folder / 'd-link').is_symlink())
        self.intact()

    def test_page_navigation_clamps(self):
        for n in range(10):
            (self.folder / f'row-{n}').touch()
        self.assertIn('5/11', self.screen(PGDN, rows=9, cols=28))
        self.assertIn('11/11', self.screen(PGDN * 4, rows=9, cols=28))
        self.assertIn('1/11', self.screen(PGUP, rows=9, cols=28))
        self.screen(b':page down\rRchosen\r', rows=9, cols=28)
        self.assertFalse((self.folder / 'row-3').exists())
        self.assertEqual((self.folder / 'chosen').read_bytes(), b'')
        self.intact()

    def test_width_breakpoints_and_counters(self):
        (self.folder / 'dir').mkdir()
        (self.folder / 'link').symlink_to(self.note)
        (self.folder / 'size').write_bytes(b'x' * 1536)
        for cols in (28, 57, 58, 89, 90, 110):
            with self.subTest(cols=cols):
                view = self.screen(b' ', cols=cols)
                for text in ('dir/', 'link@', '1.5 KiB', '2/4', '1 marked', ': commands', '? help'):
                    self.assertIn(text, view)
                self.assertEqual('Parent' in view, cols >= 90)
                self.assertEqual('Link →' in view, cols >= 58)
                self.assertTrue(all(len(line) <= cols for line in view.splitlines()))
        self.assertIn('Copy 1', self.screen(b'yj', cols=28))
        self.intact()

    def test_compact_resize_closes_palette(self):
        self.assertIn('resize', self.screen(b':trash\ry', rows=5, cols=27))
        # The old command must be gone and queued text must not act in Browse.
        sequence = (b':trash', resize(5, 27), b'\r', resize(10, 60))
        view = self.screen(*sequence, b'aok\r')
        self.assertIn('Input cancelled', view)
        self.assertFalse((self.folder / 'ok').exists())
        self.intact()
        self.screen(*sequence, ESC, b'aok\r')
        self.assertTrue((self.folder / 'ok').is_file())
        self.intact()

    def test_completion_limit_keeps_input(self):
        parent = self.folder / 'many'
        parent.mkdir()
        (parent / 'docs').mkdir()
        for i in range(4096):
            (parent / str(i)).touch()
        view = self.screen(b'gmany/do\t')
        self.assertIn('Too many entries', view)
        self.assertIn('Go to: many/do▏', view)
        self.intact()

    def test_stale_completion_does_not_navigate(self):
        dest = self.folder / 'docs'
        dest.mkdir()
        view = self.screen(b'gdo\t', lambda _: dest.rename(self.folder / 'saved'), b'\r')
        self.assertIn('Error:', view)
        self.assertTrue((self.folder / 'saved').is_dir())
        self.intact()

    def test_prompt_shortcuts_visible_at_28(self):
        view = self.screen(b'g', cols=28, rows=6)
        self.assertIn('Tab dirs', view)
        self.assertIn('Esc back', view)
        self.assertIn('No visible entries', self.screen(b'/xyz\r', cols=28, rows=6))
        self.assertIn('note', self.screen(b':trash', cols=28, rows=6))
        self.intact()

    def test_filter_edited_then_rename(self):
        sibling = self.folder / 'archive'
        sibling.write_bytes(b'other')
        self.screen(b'/noe' + LEFT + b't\r:rename\rnwe' + LEFT + DELETE + LEFT + b'e\r')
        self.assertFalse(self.note.exists())
        self.assertEqual((self.folder / 'new').read_bytes(), b'keep me')
        self.assertEqual(sibling.read_bytes(), b'other')

    def test_stale_trash_never_retargets(self):
        def replace(_):
            self.note.rename(self.folder / 'saved')
            self.note.write_bytes(b'replacement')
        view = self.screen(b':trash\r', replace, b'y', path=os.defpath)
        self.assertIn('changed', view)
        self.assertEqual((self.folder / 'saved').read_bytes(), b'keep me')
        self.assertEqual(self.note.read_bytes(), b'replacement')
        self.assertFalse((self.base / 'share/Trash/files/note').exists())


if __name__ == '__main__':
    unittest.main(verbosity=2)
