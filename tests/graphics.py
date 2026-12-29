"""Exercise Kitty's direct graphics stream over an isolated controlling PTY."""

import base64
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import tempfile
import termios
import time
import unittest
import zlib

from terminal_safety import BINARY


PIXEL = b'\xf1\x9c\x22\xff'
APC = re.compile(rb'\x1b_G([^;\x1b]+)(?:;([^\x1b]*))?\x1b\\')


def png(w=80, h=40):
    def chunk(tag, data):
        return (struct.pack('>I', len(data)) + tag + data
                + struct.pack('>I', zlib.crc32(tag + data)))
    header = struct.pack('>IIBBBBB', w, h, 8, 6, 0, 0, 0)
    pixels = zlib.compress((b'\0' + PIXEL * w) * h)
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', header)
            + chunk(b'IDAT', pixels) + chunk(b'IEND', b''))


class Graphics(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.file = self.root / 'a.PNG'
        self.file.write_bytes(png())
        (self.root / 'b.txt').write_text('ordinary text')

    def start(self, controlling=True, **overrides):
        self.master, self.slave = pty.openpty()
        for fd in (self.master, self.slave):
            self.addCleanup(os.close, fd)
        self.before = termios.tcgetattr(self.slave)
        termios.tcsetwinsize(self.slave, (24, 100))

        def setup():
            os.setsid()
            if controlling:
                fcntl.ioctl(0, termios.TIOCSCTTY, 0)

        env = dict(HOME=str(self.root), PATH=os.defpath, LANG='C.UTF-8', TERM='xterm-kitty')
        env.update(overrides)
        self.app = subprocess.Popen([BINARY, '--select', self.file], cwd=self.root, env=env,
                                    stdin=self.slave, stdout=self.slave, stderr=self.slave,
                                    preexec_fn=setup)
        self.addCleanup(self.stop)

    def stop(self):
        if self.app.poll() is None:
            self.app.kill()
            self.app.wait()

    def read(self, until=None, timeout=.25):
        end = time.monotonic() + timeout
        buf = bytearray()
        while time.monotonic() < end:
            if not select.select([self.master], [], [], max(0, end-time.monotonic()))[0]:
                break
            buf.extend(os.read(self.master, 65536))
            if until and re.search(until, buf):
                break
        if until:
            self.assertTrue(re.search(until, buf), f'missing {until!r}: {buf[-160:]!r}')
        return bytes(buf)

    def picture(self):
        raw = self.read(rb'\x1b_G[^;\x1b]*m=0;[^\x1b]+\x1b\\', 3)
        parts = APC.findall(raw)
        frames = [(dict(pair.split(b'=') for pair in head.split(b',')), data)
                  for head, data in parts if data]
        head = frames[0][0]
        self.assertEqual((head[b'a'], head[b'f'], head[b't']), (b'T', b'32', b'd'))
        self.assertEqual((int(head[b's']), int(head[b'v'])), (80, 40))
        self.assertGreater(int(head[b'i']), 0)
        self.assertGreater(len(frames), 1)
        for idx, (fields, payload) in enumerate(frames):
            self.assertEqual(fields[b'q'], b'2')
            self.assertEqual(fields[b'm'], b'1' if idx+1 < len(frames) else b'0')
            self.assertLessEqual(len(payload), 4096)
        self.assertEqual(base64.b64decode(b''.join(p for _, p in frames), validate=True),
                         PIXEL * 80 * 40)
        self.delete = rb'\x1b_Ga=d,d=I,i=' + head[b'i'] + rb',q=2\x1b\\'

    def quit(self):
        os.write(self.master, b'q')
        final = self.read(rb'\x1b\[\?1049l', 2)
        self.assertEqual(self.app.wait(timeout=2), 0)
        self.assertEqual(termios.tcgetattr(self.slave), self.before)
        return final

    def test_chunks_and_exit(self):
        self.start()
        self.picture()
        self.assertRegex(self.quit(), self.delete)

    def test_leave_and_return(self):
        self.start()
        self.picture()
        os.write(self.master, b'j')
        text = self.read(rb'ordinary', 2)
        self.assertRegex(text, self.delete)
        self.assertNotIn(b'a=T', text)
        os.write(self.master, b'k')
        self.picture()
        self.quit()

    def test_theme_preview_hides_image(self):
        self.start()
        self.picture()
        os.write(self.master, b'T')
        self.assertRegex(self.read(rb'Themes', 2), self.delete)
        os.write(self.master, b'paper')
        self.assertNotIn(b'a=T', self.read())
        os.write(self.master, b'\x1b[27u')
        self.picture()
        self.quit()
        self.assertEqual(self.file.read_bytes(), png())

    def test_prompt_and_resize(self):
        self.start()
        self.picture()
        os.write(self.master, b'D')
        prompt = self.read(rb'confirm', 2)
        self.assertRegex(prompt, self.delete)
        os.write(self.master, b'n')
        self.picture()
        termios.tcsetwinsize(self.slave, (8, 45))
        self.read(self.delete, 2)
        self.assertNotIn(b'a=T', self.read())
        termios.tcsetwinsize(self.slave, (28, 120))
        self.picture()
        self.quit()
        self.assertEqual(self.file.read_bytes(), png())

    def test_resize_without_sigwinch(self):
        # A detached sandbox can have valid TTY descriptors but no foreground pgrp.
        self.start(controlling=False)
        self.picture()
        termios.tcsetwinsize(self.slave, (10, 48))
        self.read(self.delete, 2)
        self.assertNotIn(b'a=T', self.read())
        termios.tcsetwinsize(self.slave, (24, 100))
        self.picture()
        self.quit()

    def test_stale_selection(self):
        self.start()
        self.picture()
        os.write(self.master, b'j')
        self.read(rb'ordinary', 2)
        self.file.rename(self.root / 'old')
        self.file.write_bytes(png())
        os.write(self.master, b'k')
        self.assertNotIn(b'\x1b_G', self.read() + self.quit())

    def fallback(self, **env):
        self.start(**env)
        raw = self.read() + self.quit()
        self.assertIn(b'FSX', raw)
        self.assertNotIn(b'\x1b_G', raw)

    def test_large_thumbnail(self):
        self.file.write_bytes(png(1600, 800))
        self.start()
        raw = self.read(rb'\x1b_G[^;\x1b]*m=0;[^\x1b]+\x1b\\', 8)
        frames = APC.findall(raw)
        self.assertIn(b's=768,v=384,', frames[0][0])
        self.assertIn(b'o=z,', frames[0][0])
        data = base64.b64decode(b''.join(p for _, p in frames), validate=True)
        self.assertEqual(zlib.decompress(data), PIXEL * 768 * 384)
        self.quit()

    def test_opt_out(self):
        self.fallback(FSX_IMAGES='off')

    def test_other_terminal(self):
        self.fallback(TERM='xterm-256color', KITTY_WINDOW_ID='1')

    def test_multiplexer(self):
        self.fallback(TMUX='example')

    def test_link(self):
        self.file.rename(self.root / 'real')
        self.file.symlink_to('real')
        self.fallback()

    def test_corrupt(self):
        self.file.write_bytes(png()[:39] + b'\x1b_Ga=d\x1b\\')
        self.fallback()

    def test_dimensions(self):
        self.file.write_bytes(png(8193, 1))
        self.fallback()

    def test_file_size(self):
        with self.file.open('ab') as out:
            out.truncate(16 * 1024 * 1024 + 1)
        self.fallback()


if __name__ == '__main__':
    unittest.main()
