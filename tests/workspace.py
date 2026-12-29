"""Interactive workspace checks. All files and homes are disposable."""
import unittest
import commands


class Workspace(unittest.TestCase):
    setUp = commands.Commands.setUp
    screen = commands.Commands.screen

    def test_quick_pick(self):
        target = self.folder / 'Garden Review.md'
        target.write_text('review')
        self.assertIn('Quick pick', self.screen(b';grmd'))
        self.assertIn('marked · Garden Review.md', self.screen(b';gRmD\r'))
        self.assertIn('2/2', self.screen(b';not\r'))
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_pick_basket(self):
        (self.folder / 'beach.png').touch()
        (self.folder / 'books.pdf').touch()
        self.assertIn('2 marked', self.screen(b';png\t\x7f\x7f\x7fnot\t\r'))
        self.assertIn('0 marked · beach.png', self.screen(b';note\t' + commands.ESC))
        self.assertIn('No matches', self.screen(b';nonesuch\r'))
        self.assertIn('1 marked', self.screen(b':quick pick\rpdf\t\r'))
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_compare(self):
        dest = self.base / 'other'
        dest.mkdir()
        for name, value in [('shared', b'123'), ('long', b'1234'), ('link', b'copy')]:
            (self.folder / name).write_bytes(value)
        (dest / 'shared').write_bytes(b'456')
        (dest / 'long').write_bytes(b'5')
        (dest / 'link').symlink_to('absent')
        (dest / 'remote').touch()
        pair = b'\\\tg../other\r\t'
        view = self.screen(pair + b'=', cols=100, rows=18)
        for status in ('Compare', 'Here only', 'There only', 'Size differs', 'Type differs', 'Same size'):
            self.assertIn(status, view)
        self.assertIn('Open a split', self.screen(b'='))
        self.assertIn('Compare', self.screen(pair + b':compare\r'))
        self.assertEqual((dest / 'shared').read_bytes(), b'456')
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_missing_copy(self):
        dest = self.base / 'other'
        dest.mkdir()
        (self.folder / 'existing').write_bytes(b'local')
        (dest / 'existing').write_bytes(b'remote')
        (self.folder / 'link').symlink_to('note')
        (self.folder / 'subdir').mkdir()
        pair = b'\\\tg../other\r\t'
        self.assertIn('1 marked', self.screen(pair + b'=m'))
        self.assertFalse((dest / 'note').exists())
        self.screen(pair + b'=my\tp')
        self.assertEqual((dest / 'note').read_bytes(), b'keep me')
        self.assertEqual((dest / 'existing').read_bytes(), b'remote')
        self.assertEqual(sorted(p.name for p in dest.iterdir()), ['existing', 'note'])

    def test_details(self):
        (self.folder / 'very long filename that needs room to breathe.jpg').write_bytes(b'picture')
        view = self.screen(b'jZ', cols=108)
        for text in ('Details', 'Modified', 'Size', 'Image', 'very long filename that needs room to breathe.jpg'):
            self.assertIn(text, view)
        self.assertNotIn('Parent', view)
        self.assertIn('Parent', self.screen(b'ZZ', cols=108))
        self.assertIn('Details', self.screen(b':details\r', cols=65))
        self.assertIn('1 marked', self.screen(b' Zj', cols=28, rows=6))

    def test_tab_strip(self):
        (self.folder / 'Projects').mkdir()
        view = self.screen(b'tl', cols=116)
        self.assertIn('1 folder', view.splitlines()[0])
        self.assertIn('2 Projects', view.splitlines()[0])
        self.assertIn('[1/2]', self.screen(b'tl1', cols=116))
        self.screen(b'tl12aDraft\r')
        self.assertTrue((self.folder / 'Projects' / 'Draft').is_file())
        self.assertFalse((self.folder / 'Draft').exists())

    def test_browse_dashboard(self):
        (self.folder / 'travel.png').write_bytes(b'image')
        view = self.screen(b'j', cols=118, rows=18)
        for text in ('BROWSE', 'Image', '5 B', '; pick', 'Z details', 'Preview'):
            self.assertIn(text, view)
        self.assertIn('y copy', self.screen(b' ', cols=103))
        self.assertIn('P review', self.screen(b'y', cols=103))
        self.assertIn('= compare', self.screen(b'\\', cols=103))
        self.assertIn('No matches', self.screen(b'/xyz\r', cols=90))
        self.assertIn('New file', self.screen(b':new file', cols=84))

    def test_split_badge(self):
        self.assertNotIn('solo', self.screen(b't\\\t', cols=100).splitlines()[0])
        self.assertIn('solo', self.screen(b't\\\t', cols=48).splitlines()[0])

    def test_picker_tray(self):
        (self.folder / 'travel.png').touch()
        view = self.screen(b';note\t\x7f\x7f\x7f\x7ftrv', cols=104)
        self.assertIn('Selection', view)
        self.assertIn('note', view)
        self.assertIn('travel.png', view)

    def test_command_sections(self):
        self.assertIn('Navigate', self.screen(b':', cols=98))
        self.assertIn('Transfer', self.screen(b':copy', cols=98))

    def test_compare_differences(self):
        dest = self.base / 'other'
        dest.mkdir()
        (dest / 'note').write_bytes(b'another')
        (dest / 'unique').touch()
        pair = b'\\\tg../other\r\t='
        result = self.screen(pair + b'd', rows=10, cols=80)
        self.assertIn('Differences', result)
        self.assertNotIn('Same size', result)
        self.assertIn('unique', result)
        self.assertIn('Same size', self.screen(pair + b'dd'))
        self.assertIn('No differences', self.screen(b'\\=d', cols=28, rows=6))

    def test_compare_changed_peer(self):
        dest = self.base / 'other'
        dest.mkdir()
        view = self.screen(b'\\\tg../other\r\t=', lambda _: (dest / 'note').write_bytes(b'new'), b'm')
        self.assertIn('marks unchanged', view)
        self.assertEqual((dest / 'note').read_bytes(), b'new')
        self.assertEqual(self.note.read_bytes(), b'keep me')

    def test_picker_changed_entry(self):
        def replace(_):
            self.note.rename(self.folder / 'saved')
            self.note.write_text('replacement')
        view = self.screen(b';note\t', replace, b'\r')
        self.assertIn('changed', view)
        self.assertEqual(self.note.read_text(), 'replacement')
        self.assertEqual((self.folder / 'saved').read_bytes(), b'keep me')

    def test_workspace_help(self):
        import subprocess
        result = subprocess.run([commands.pty.BINARY, '--help'], capture_output=True, check=True)
        self.assertIn(b'; quick pick', result.stdout)
        self.assertIn(b'= compare', result.stdout)
        self.assertIn(b'Z details', result.stdout)


if __name__ == '__main__':
    unittest.main()
