//! One visible Kitty placement, one cached thumbnail and at most one decoder.
//! File names and encoded files never enter the terminal graphics stream.
use std::{
    env,
    fs::File,
    io::{self, Cursor, Read, Write},
    os::fd::AsRawFd,
    thread::{self, JoinHandle},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::ZlibEncoder};
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use ratatui::layout::Rect;

use crate::{App, Entry, Mode, inspect};

const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 24_000_000;
const THUMB: u32 = 768;

struct Picture {
    caption: String,
    width: u32,
    height: u32,
    pixels: String,
    compressed: bool,
}

fn decode(entry: &Entry, node: File) -> Option<Picture> {
    // Reopen the already pinned regular inode, not a possibly replaced pathname.
    let file = File::open(format!("/proc/self/fd/{}", node.as_raw_fd())).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != entry.size {
        return None;
    }
    entry.check_metadata(&node.metadata().ok()?).ok()?;
    thumbnail(bytes)
}

fn thumbnail(bytes: Vec<u8>) -> Option<Picture> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader
        .format()?
        .extensions_str()
        .first()?
        .to_ascii_uppercase();
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > MAX_PIXELS
        || decoder.total_bytes() > 128 * 1024 * 1024
    {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let caption = format!(" {format} · {} × {}", image.width(), image.height());
    if image.width().max(image.height()) > THUMB {
        image = image.thumbnail(THUMB, THUMB);
    }
    let rgba = image.into_rgba8();
    let compressed = rgba.as_raw().len() > 32 * 1024;
    let pixels = if compressed {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(rgba.as_raw()).ok()?;
        STANDARD.encode(encoder.finish().ok()?)
    } else {
        STANDARD.encode(rgba.as_raw())
    };
    Some(Picture {
        caption,
        width: rgba.width(),
        height: rgba.height(),
        pixels,
        compressed,
    })
}

// Fit in physical pixels first. Row and column counts alone distort portraits.
fn fit(bounds: Rect, width: u32, height: u32, cell: (f64, f64)) -> Rect {
    let cols = f64::from(width) / cell.0;
    let rows = f64::from(height) / cell.1;
    let scale = (f64::from(bounds.width) / cols).min(f64::from(bounds.height) / rows);
    let w = ((cols * scale).round() as u16).clamp(1, bounds.width);
    let h = ((rows * scale).round() as u16).clamp(1, bounds.height);
    Rect::new(
        bounds.x + (bounds.width - w) / 2,
        bounds.y + (bounds.height - h) / 2,
        w,
        h,
    )
}

fn cell_size() -> (f64, f64) {
    if let Ok(s) = crossterm::terminal::window_size() {
        if s.width > 0 && s.height > 0 && s.columns > 0 && s.rows > 0 {
            return (
                f64::from(s.width) / f64::from(s.columns),
                f64::from(s.height) / f64::from(s.rows),
            );
        }
    }
    (8.0, 16.0)
}

impl Picture {
    fn send(&self, out: &mut impl Write, id: u32, area: Rect) -> io::Result<()> {
        let rect = fit(area, self.width, self.height, cell_size());
        write!(out, "\x1b7\x1b[{};{}H", rect.y + 1, rect.x + 1)?;
        write!(
            out,
            "\x1b_Ga=T,f=32,t=d,s={},v={},i={id},c={},r={},C=1,",
            self.width, self.height, rect.width, rect.height
        )?;
        if self.compressed {
            out.write_all(b"o=z,")?;
        }
        let chunks = self.pixels.as_bytes().chunks(4096);
        let last = chunks.len() - 1;
        for (index, chunk) in chunks.enumerate() {
            if index != 0 {
                out.write_all(b"\x1b_G")?;
            }
            write!(out, "q=2,m={};", u8::from(index != last))?;
            out.write_all(chunk)?;
            out.write_all(b"\x1b\\")?;
        }
        out.write_all(b"\x1b8")?;
        out.flush()
    }
}

fn candidate(entry: &Entry) -> bool {
    entry.regular
        && !entry.link
        && (1..=MAX_FILE).contains(&entry.size)
        && entry.path.extension().is_some_and(|ext| {
            ["png", "jpg", "jpeg", "webp", "gif"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}

pub struct Graphics {
    id: u32,
    job: Option<(Entry, JoinHandle<Option<Picture>>)>,
    cache: Option<(Entry, Option<Picture>)>,
    requested: Option<Rect>,
    visible: bool,
}

impl Graphics {
    pub fn new() -> Self {
        let enabled = env::var("TERM").as_deref() == Ok("xterm-kitty")
            && env::var_os("TMUX").is_none()
            && env::var_os("STY").is_none()
            && env::var("FSX_IMAGES").as_deref() != Ok("off");
        Self {
            id: if enabled {
                0x4600_0000 | std::process::id()
            } else {
                0
            },
            job: None,
            cache: None,
            requested: None,
            visible: false,
        }
    }

    pub fn loading(&self) -> bool {
        self.job.is_some()
    }

    pub fn begin_frame(&mut self) {
        self.requested = None;
        if self.job.as_ref().is_some_and(|(_, job)| job.is_finished()) {
            if let Some((entry, job)) = self.job.take() {
                self.cache = Some((entry, job.join().ok().flatten()));
            }
        }
    }

    pub fn preview(&mut self, app: &App, pane: Rect) -> Option<&str> {
        if self.id == 0 || !matches!(app.mode, Mode::Browse) || pane.width < 8 || pane.height < 6 {
            return None;
        }
        let entry = app.current().filter(|e| candidate(e))?;
        let (dir, node) = inspect::pin(entry).ok()?;
        app.check_directory_handle(&dir).ok()?;
        if let Some((_, cached)) = self.cache.as_ref().filter(|(old, _)| old.same_entry(entry)) {
            let picture = cached.as_ref()?;
            // Leave a caption, gutter and border outside the placement.
            self.requested = Some(Rect::new(
                pane.x + 2,
                pane.y + 3,
                pane.width - 4,
                pane.height - 5,
            ));
            return Some(&picture.caption);
        }
        if self.job.is_none() {
            let selected = entry.clone();
            let job = thread::Builder::new()
                .name("thumbnail".into())
                .spawn(move || decode(&selected, node))
                .ok()?;
            self.job = Some((entry.clone(), job));
        }
        Some(" Loading image…")
    }

    pub fn paint(&mut self) -> io::Result<()> {
        if let (Some(area), Some((_, Some(image)))) = (self.requested, &self.cache) {
            if !self.visible {
                self.visible = true;
                image.send(&mut io::stdout().lock(), self.id, area)?;
            }
        } else {
            self.clear()?;
        }
        Ok(())
    }

    pub fn clear(&mut self) -> io::Result<()> {
        if self.visible {
            let mut out = io::stdout().lock();
            write!(out, "\x1b_Ga=d,d=I,i={},q=2\x1b\\", self.id)?;
            out.flush()?;
            self.visible = false;
        }
        Ok(())
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_supported_formats_without_file_extensions() {
        use image::ImageFormat::{Gif, Jpeg, Png, WebP};
        for format in [Png, Jpeg, WebP, Gif] {
            let image = DynamicImage::new_rgb8(11, 24);
            let mut output = Cursor::new(Vec::new());
            image.write_to(&mut output, format).unwrap();
            let result = thumbnail(output.into_inner()).unwrap();
            assert_eq!((result.width, result.height), (11, 24));
            assert_eq!(STANDARD.decode(result.pixels).unwrap().len(), 11 * 24 * 4);
        }
        assert!(thumbnail(b"this is not an image".to_vec()).is_none());
    }

    #[test]
    fn fit_uses_physical_aspect_and_centers() {
        let pane = Rect::new(8, 2, 40, 20);
        assert_eq!(fit(pane, 200, 400, (10., 20.)), Rect::new(18, 2, 20, 20));
        assert_eq!(fit(pane, 400, 200, (10., 20.)), Rect::new(8, 7, 40, 10));
        assert_eq!(fit(pane, 1, 8192, (10., 20.)).width, 1);
    }
}
