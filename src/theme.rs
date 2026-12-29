//! Palettes are immutable. Only the UI thread chooses a palette for a frame.
mod catalog;
mod picker;
mod preference;
pub use picker::Picker;
pub use preference::save;

use catalog::THEMES;
use ratatui::style::{Color, Style, Stylize};
use std::{cell::Cell, env, sync::OnceLock};

pub fn name(index: usize) -> &'static str {
    THEMES[index].name
}

struct Theme {
    name: &'static str,
    family: &'static str,
    rgb: [u32; 11],
}

impl Theme {
    const fn new(name: &'static str, family: &'static str, rgb: [u32; 11]) -> Self {
        Self { name, family, rgb }
    }
}

pub fn list(mut out: impl std::io::Write) -> std::io::Result<()> {
    for t in THEMES {
        writeln!(out, "{}\t{}", t.name, t.family)?;
    }
    Ok(())
}

fn lookup(id: &str) -> Option<usize> {
    THEMES.iter().position(|t| t.name.eq_ignore_ascii_case(id))
}

pub fn initial() -> usize {
    env::var("FSX_THEME")
        .ok()
        .and_then(|s| lookup(&s))
        .or_else(preference::read)
        .unwrap_or(0)
}

thread_local! {
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}

pub fn begin(index: usize) {
    CURRENT.set(index);
}

// The first 16 ANSI colours depend on the terminal profile. Quantize to
// the fixed cube or greyscale ramp instead, once per palette.
fn indexed([r, g, b]: [u8; 3]) -> Color {
    const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let rgb = [r, g, b].map(i32::from);
    let cube = rgb.map(|v| {
        LEVELS.iter().position(|&x| x >= v).map_or(5, |i| {
            if i > 0 && v - LEVELS[i - 1] < LEVELS[i] - v {
                i - 1
            } else {
                i
            }
        })
    });
    let grey = ((rgb.iter().sum::<i32>() / 3 - 3) / 10).clamp(0, 23);
    let distance = |p: [i32; 3]| rgb.iter().zip(p).map(|(x, y)| (x - y).pow(2)).sum::<i32>();
    if distance([8 + grey * 10; 3]) < distance(cube.map(|i| LEVELS[i])) {
        Color::Indexed(232 + grey as u8)
    } else {
        Color::Indexed((16 + 36 * cube[0] + 6 * cube[1] + cube[2]) as u8)
    }
}

fn palette(index: usize) -> &'static [Color; 11] {
    static COLORS: OnceLock<Vec<[Color; 11]>> = OnceLock::new();
    &COLORS.get_or_init(|| {
        let term = env::var("TERM").unwrap_or_default();
        let full = matches!(env::var("COLORTERM").as_deref(), Ok("truecolor" | "24bit"))
            || term == "xterm-kitty";
        THEMES
            .iter()
            .enumerate()
            .map(|(i, theme)| {
                // Keep the original terminal-native Harbor fallback.
                if !full && (i == 0 || !term.contains("256color")) {
                    use Color::*;
                    return [
                        Reset,
                        Reset,
                        Reset,
                        DarkGray,
                        Gray,
                        Reset,
                        LightCyan,
                        LightBlue,
                        Yellow,
                        LightMagenta,
                        LightRed,
                    ];
                }
                theme.rgb.map(|n| {
                    let [_, r, g, b] = n.to_be_bytes();
                    if full {
                        Color::Rgb(r, g, b)
                    } else {
                        indexed([r, g, b])
                    }
                })
            })
            .collect()
    })[index]
}

fn role(i: usize) -> Color {
    palette(CURRENT.get())[i]
}
pub fn canvas() -> Color {
    role(0)
}
pub fn panel() -> Color {
    role(1)
}
pub fn band() -> Color {
    role(2)
}
pub fn edge() -> Color {
    role(3)
}
pub fn muted() -> Color {
    role(4)
}
pub fn ink() -> Color {
    role(5)
}
pub fn mint() -> Color {
    role(6)
}
pub fn sky() -> Color {
    role(7)
}
pub fn gold() -> Color {
    role(8)
}
pub fn plum() -> Color {
    role(9)
}
pub fn danger() -> Color {
    role(10)
}
pub fn inverse() -> Color {
    match canvas() {
        Color::Reset => Color::Black,
        c => c,
    }
}
pub fn focus() -> Style {
    Style::new().fg(inverse()).bg(mint()).bold()
}
pub fn parked() -> Style {
    Style::new().fg(ink()).bg(match band() {
        Color::Reset => Color::DarkGray,
        c => c,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(n: u32, reduced: bool) -> f64 {
        let [_, r, g, b] = n.to_be_bytes();
        let rgb = if !reduced {
            [r, g, b]
        } else {
            match indexed([r, g, b]) {
                Color::Indexed(i @ 232..=255) => [8 + (i - 232) * 10; 3],
                Color::Indexed(i @ 16..=231) => {
                    let n = i - 16;
                    [n / 36, n / 6 % 6, n % 6].map(|v| [0, 95, 135, 175, 215, 255][v as usize])
                }
                _ => panic!("expected a fixed xterm colour"),
            }
        };
        let [r, g, b] = rgb.map(|c| {
            let x = f64::from(c) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[test]
    fn text_contrast_on_all_surfaces() {
        for theme in THEMES {
            for reduced in [false, true] {
                let c = theme.rgb.map(|n| luminance(n, reduced));
                for &bg in &c[..3] {
                    for &fg in &c[4..] {
                        let ratio = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
                        assert!(
                            ratio >= 4.5,
                            "{}: {ratio:.2} (indexed: {reduced})",
                            theme.name
                        );
                    }
                }
            }
        }
    }
}
