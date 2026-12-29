//! A quiet, high-contrast workspace on true-colour terminals. Keep the
//! terminal's own default surfaces on legacy colour setups.
use ratatui::style::{Color, Style, Stylize};
use std::sync::OnceLock;

fn full() -> bool {
    static FULL: OnceLock<bool> = OnceLock::new();
    *FULL.get_or_init(|| {
        matches!(
            std::env::var("COLORTERM").as_deref(),
            Ok("truecolor" | "24bit")
        ) || std::env::var("TERM").as_deref() == Ok("xterm-kitty")
    })
}
fn tone(rgb: u32, fallback: Color) -> Color {
    if full() {
        Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
    } else {
        fallback
    }
}
pub fn canvas() -> Color {
    tone(0x101524, Color::Reset)
}
pub fn panel() -> Color {
    tone(0x161e30, Color::Reset)
}
pub fn band() -> Color {
    tone(0x202c44, Color::Reset)
}
pub fn edge() -> Color {
    tone(0x394b69, Color::DarkGray)
}
pub fn muted() -> Color {
    tone(0xa0b2ca, Color::Gray)
}
pub fn ink() -> Color {
    tone(0xdfeafb, Color::Reset)
}
pub fn mint() -> Color {
    tone(0x6ce4ca, Color::LightCyan)
}
pub fn sky() -> Color {
    tone(0x90b9ff, Color::LightBlue)
}
pub fn gold() -> Color {
    tone(0xffcc88, Color::Yellow)
}
pub fn focus() -> Style {
    Style::new()
        .fg(tone(0x0b2430, Color::Black))
        .bg(mint())
        .bold()
}
pub fn parked() -> Style {
    Style::new().fg(ink()).bg(tone(0x2d405d, Color::DarkGray))
}
