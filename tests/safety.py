"""Trash visibility and hard-link batch regressions on disposable Linux files."""
import os
from pathlib import Path
import unittest

import terminal_safety as harness


class BatchSafety(unittest.TestCase):
    drive = harness.TerminalSafety.drive
    setUp = harness.TerminalSafety.setUp
    prefix = '\u0644\u0627' * 18

    @property
    def trash(self):
        return self.base / 'share/Trash/files'

    def test_clipped_single(self):
        entry = self.note.rename(self.folder / (self.prefix + 'ZETA'))
        screen = self.drive(b'Dyq', rows=10, cols=28)
        self.assertIn(b'Blocked', screen)
        self.assertEqual(entry.read_bytes(), b'keep me')
        self.assertFalse(self.trash.exists())

    def test_clipped_pair(self):
        first = self.note.rename(self.folder / (self.prefix + 'ALFA'))
        last = self.folder / (self.prefix + 'ZETA')
        last.write_bytes(b'last')
        self.drive(b'  Dyq', rows=10, cols=28)
        self.assertTrue(first.exists() and last.exists())
        self.assertEqual((first.read_bytes(), last.read_bytes()), (b'keep me', b'last'))

    @unittest.skipUnless(Path('/usr/bin/gio').exists(), 'requires GIO trash')
    def test_quoted_row_fits_exactly(self):
        entry = self.note.rename(self.folder / (self.prefix + 'ZETA'))
        screen = self.drive(b'Dyq', rows=10, cols=45)
        self.assertIn(b'ZETA"', screen)
        self.assertFalse(entry.exists())
        self.assertEqual((self.trash / entry.name).read_bytes(), b'keep me')

    def test_closing_quote_would_be_missing(self):
        entry = self.note.rename(self.folder / (self.prefix + 'ZETA'))
        self.drive(b'Dyq', rows=10, cols=44)
        self.assertTrue(entry.exists())

    def links(self):
        a = self.note.rename(self.folder / 'a')
        b = self.folder / 'b'
        os.link(a, b)
        return a, b

    def test_move_preserves_three_names_and_identity(self):
        a, b = self.links()
        os.link(a, self.folder / 'c')
        old = a.stat().st_ino
        z = self.folder / 'z'
        z.mkdir()
        self.drive(b'   xlpq')
        self.assertEqual(list(self.folder.iterdir()), [z])
        for name in 'abc':
            self.assertEqual((z / name).stat().st_ino, old)
            self.assertEqual((z / name).read_bytes(), b'keep me')

    @unittest.skipUnless(Path('/usr/bin/gio').exists(), 'requires GIO trash')
    def test_trash_both_names_recoverable(self):
        a, b = self.links()
        self.drive(b'  Dyq')
        self.assertFalse(a.exists() or b.exists())
        self.assertTrue((self.trash / 'a').samefile(self.trash / 'b'))
        self.assertEqual((self.trash / 'b').read_bytes(), b'keep me')
        for name in 'ab':
            self.assertIn('/folder/' + name, (self.trash.parent / 'info' / (name + '.trashinfo')).read_text())

    def test_retry_after_unrelated_collision(self):
        a, b = self.links()
        c = b.rename(self.folder / 'c')
        b.write_bytes(b'second')
        z = self.folder / 'z'
        z.mkdir()
        (z / 'b').write_bytes(b'protected')

        def resolve(_):
            self.assertEqual((z / 'b').read_bytes(), b'protected')
            self.assertFalse(a.exists())
            self.assertTrue(c.samefile(z / 'a'))
            (z / 'b').rename(z / 'saved')

        self.drive((b'   xlp', resolve, b'pq'))
        self.assertEqual((z / 'saved').read_bytes(), b'protected')
        self.assertEqual((z / 'b').read_bytes(), b'second')
        self.assertTrue((z / 'c').samefile(z / 'a'))
        self.assertEqual(list(self.folder.iterdir()), [z])

    def test_no_follow_for_hard_linked_symlinks(self):
        a, b = self.folder / 'a', self.folder / 'b'
        a.symlink_to(self.other)
        os.link(a, b, follow_symlinks=False)
        z = self.folder / 'z'
        z.mkdir()
        self.drive(b'  xjlpq')
        self.assertTrue((z / 'a').is_symlink() and (z / 'b').is_symlink())
        self.assertEqual((z / 'a').lstat().st_ino, (z / 'b').lstat().st_ino)
        self.assertEqual(self.other.read_bytes(), b'different contents')
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_pending_link_changed_before_paste(self):
        a, b = self.links()
        z = self.folder / 'z'
        z.mkdir()
        self.drive((b'  xl', lambda _: b.write_bytes(b'changed'), b'pq'))
        self.assertEqual(list(z.iterdir()), [])
        self.assertTrue(a.samefile(b))
        self.assertEqual(a.read_bytes(), b'changed')

    @unittest.skipUnless(Path('/usr/bin/gio').exists(), 'requires GIO trash')
    def test_dont_accept_edits_during_trash(self):
        a, b = self.links()
        wrapper = self.base / 'gio'
        wrapper.write_text('#!/bin/sh\n/usr/bin/gio "$@" || exit 1\n'
                           'if [ "$3" = "$HOME/folder/a" ]; then printf edited > "$HOME/folder/b"; fi\n')
        wrapper.chmod(0o700)
        self.drive(b'  Dyq', env={'PATH': str(self.base)})
        self.assertFalse(a.exists())
        self.assertTrue(b.samefile(self.trash / 'a'))
        self.assertEqual(b.read_bytes(), b'edited')
        self.assertFalse((self.trash / 'b').exists())


if __name__ == '__main__':
    unittest.main(verbosity=2)
