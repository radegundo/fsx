use super::{cells, clip};
use crate::fsx_func::{App, Entry};
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
    widgets::{ListItem, Paragraph},
};

fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if value < 1024.0 {
            return if unit != "B" && value < 10.0 {
                format!("{value:.1} {unit}")
            } else {
                format!("{value:.0} {unit}")
            };
        }
        value /= 1024.0;
    }
    unreachable!()
}

pub fn row(item: &Entry, marked: bool, width: u16) -> ListItem<'static> {
    let mark = if marked { "* " } else { "  " };
    let (suffix, kind) = if item.directory {
        ("/", "dir".into())
    } else if item.link {
        ("@", "link".into())
    } else if item.regular {
        ("", size(item.size))
    } else {
        ("", "other".into())
    };
    // Two borders, the selection symbol and the two-cell mark.
    let room = usize::from(width).saturating_sub(5 + suffix.len());
    let meta = if room >= 18 {
        format!(" {kind:>8}")
    } else {
        String::new()
    };
    let space = room.saturating_sub(meta.len());
    let name = clip(&item.label, space, false);
    let pad = " ".repeat(space.saturating_sub(cells(&name)));
    ListItem::new(format!("{mark}{name}{suffix}{pad}{meta}"))
}

pub fn footer(app: &App, frame: &mut Frame, status: Rect, keys: Rect) {
    let position = app.cursor.selected().map_or(0, |n| n + 1);
    let info = if app.message.is_empty() {
        let clip = app
            .clipboard
            .as_ref()
            .map_or_else(String::new, |c| format!("{} · ", c.label()));
        match app.current() {
            None if app.items.is_empty() => format!(" 0/0 · {clip}No visible entries · 0 marked"),
            None => format!(
                " -/{} · {} marked · {clip}Select with ↑↓",
                app.items.len(),
                app.marked.len()
            ),
            Some(e) => format!(
                " {position}/{} · {clip}{} marked · {}",
                app.items.len(),
                app.marked.len(),
                e.label
            ),
        }
    } else {
        format!(" {}", app.message)
    };
    let legend = if keys.width < 48 {
        " : commands  ? help  q quit"
    } else if app.split_visible(frame.area()) {
        " : commands  ? help  Tab focus  b s swap  q quit"
    } else if keys.width < 80 {
        " : commands  ? help  q quit  / filter  g jump"
    } else {
        " : commands  ? help  q quit  / filter  g jump  s sort  Space mark  D Trash"
    };
    frame.render_widget(Paragraph::new(info).light_cyan(), status);
    let mut hints = Line::default();
    for hint in legend.trim().split("  ") {
        if let Some((key, action)) = hint.split_once(' ') {
            hints.push_span(Span::raw(format!(" {key} ")).yellow().bold());
            hints.push_span(Span::raw(format!("{action} ")).gray());
        }
    }
    frame.render_widget(hints, keys);
}
