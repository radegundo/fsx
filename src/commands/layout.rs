use super::{cells, clip};
use crate::fsx_func::{App, Entry};
use crate::theme::*;
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
    widgets::{ListItem, Paragraph},
};

pub(super) fn size(bytes: u64) -> String {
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

fn category(item: &Entry) -> (&'static str, ratatui::style::Color) {
    use ratatui::style::Color::*;
    if item.directory {
        return ("Folder", LightCyan);
    }
    if item.link {
        return ("Link", LightMagenta);
    }
    if !item.regular {
        return ("Other", Gray);
    }
    let ext = item
        .path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpeg" | "jpg" | "gif" | "webp" | "bmp" | "svg" | "tiff" | "avif" => {
            ("Image", Indexed(183))
        }
        "wav" | "flac" | "mp3" | "ogg" | "m4a" | "opus" => ("Audio", Indexed(221)),
        "mp4" | "mov" | "mkv" | "webm" | "avi" => ("Video", Indexed(211)),
        "tar" | "zip" | "gz" | "xz" | "rar" | "7z" | "zst" => ("Archive", Indexed(215)),
        "rs" | "py" | "c" | "js" | "cpp" | "sh" | "ts" | "go" | "html" | "css" | "java" => {
            ("Code", Indexed(114))
        }
        "csv" | "yaml" | "json" | "toml" | "xml" | "xlsx" | "tsv" => ("Data", Indexed(80)),
        "md" | "txt" | "rst" | "log" => ("Text", Indexed(117)),
        "doc" | "docx" | "pdf" | "odt" | "epub" => ("Document", Indexed(209)),
        _ => ("File", Gray),
    }
}

fn details(item: Option<&Entry>, width: u16) -> String {
    let mut meta = String::new();
    if width >= 48 {
        meta += &format!(" {:<9}", item.map_or("Kind", |e| category(e).0));
    }
    if width >= 84 {
        let mode = item.map_or_else(
            || "Mode".into(),
            |e| {
                e.stat
                    .map_or_else(|| "—".into(), |(_, m)| format!("{m:04o}"))
            },
        );
        meta += &format!(" {mode:>4} ");
    }
    if width >= 64 {
        let time: String = item.map_or_else(
            || "Modified UTC".into(),
            |e| {
                e.stat.map_or_else(
                    || "—".into(),
                    |(s, _)| crate::inspect::timestamp(s, 0).chars().take(16).collect(),
                )
            },
        );
        meta += &format!(" {time:>16}");
    }
    let len = match item {
        None => "Size".into(),
        Some(e) if e.regular => size(e.size),
        Some(_) => "—".into(),
    };
    meta + &format!(" {len:>9} ")
}

pub fn detail_header(width: u16) -> Line<'static> {
    let meta = details(None, width);
    let pad = usize::from(width).saturating_sub(cells(&meta) + 5);
    Line::from(format!("    {:pad$}{meta}", "Name"))
        .light_cyan()
        .bold()
}
pub fn detail_row(item: &Entry, marked: bool, width: u16) -> ListItem<'static> {
    let meta = details(Some(item), width);
    let room = usize::from(width).saturating_sub(cells(&meta) + 5);
    let label = clip(&item.label, room, false);
    let pad = room.saturating_sub(cells(&label));
    ListItem::new(Line::from(vec![
        Span::raw(if marked { "* " } else { "  " }),
        Span::raw(label),
        Span::raw(format!("{:pad$}{meta}", "")).fg(category(item).1),
    ]))
}

pub fn row(item: &Entry, marked: bool, width: u16) -> ListItem<'static> {
    let (class, tint) = category(item);
    let mark = if marked {
        "* "
    } else {
        match class {
            "Folder" => "▸ ",
            "Link" => "↗ ",
            "Image" => "◇ ",
            "Code" => "λ ",
            "Audio" => "♪ ",
            "Video" => "▶ ",
            "Archive" => "▦ ",
            "Text" | "Document" => "≡ ",
            "Data" => "# ",
            _ => "· ",
        }
    };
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
    ListItem::new(Line::from(vec![
        Span::raw(mark)
            .fg(if marked { gold() } else { tint })
            .bold(),
        Span::raw(format!("{name}{suffix}{pad}")),
        Span::raw(meta).fg(if marked { gold() } else { muted() }),
    ]))
}

pub fn header(app: &App, frame: &mut Frame, area: Rect) {
    frame.render_widget(Paragraph::new("").bg(band()), area);
    let (active, tabs) = app.tab_names();
    let width = usize::from(area.width);
    let mut strip = Line::default();
    let visible = (width / 2 / 16).min(tabs.len());
    let first = active.saturating_sub(visible / 2).min(tabs.len() - visible);
    if visible >= 2 {
        for (i, name) in tabs.iter().enumerate().skip(first).take(visible) {
            let segment = Span::raw(format!(" {} {} ", i + 1, clip(name, 11, false)));
            strip.push_span(if i == active {
                segment.style(focus())
            } else {
                segment.fg(sky())
            });
        }
    }
    let [path, bar] = ratatui::layout::Layout::horizontal([
        ratatui::layout::Constraint::Fill(1),
        ratatui::layout::Constraint::Length(strip.width() as u16),
    ])
    .areas(area);
    let title = app.navigation_title(Rect {
        height: frame.area().height,
        ..path
    });
    frame.render_widget(
        Line::from(vec![
            Span::raw(" FSX ").style(focus()),
            Span::raw(format!(" {title}")).bold(),
        ]),
        path,
    );
    frame.render_widget(strip, bar);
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
    let split = app.split_visible(frame.area());
    let mode = if split {
        "SPLIT"
    } else if app.details {
        "DETAILS"
    } else {
        "BROWSE"
    };
    let mut line = Line::default();
    if cells(&info) + 12 <= usize::from(status.width) {
        line.push_span(Span::raw(format!(" {mode} ")).style(focus()));
    }
    let color = if app.message.starts_with("Error:") {
        gold()
    } else {
        ink()
    };
    line.push_span(Span::raw(info).fg(color));
    if let Some(item) = app.current() {
        let (kind, tint) = category(item);
        let meta = if item.regular {
            format!(" {kind}  ·  {} ", size(item.size))
        } else {
            format!(" {kind} ")
        };
        if let Some(pad) = usize::from(status.width).checked_sub(line.width() + cells(&meta) + 2) {
            line.push_span(Span::raw(" ".repeat(pad + 2)));
            line.push_span(Span::raw(meta).fg(tint).bold());
        }
    }
    frame.render_widget(Paragraph::new(line).bg(band()), status);
    let legend = if keys.width < 48 {
        ": commands  ? help  q quit"
    } else if app.clipboard.is_some() && split {
        ": commands  ? help  P review  p paste  Tab focus  = compare  u clear  q quit"
    } else if split {
        ": commands  ? help  Tab focus  = compare  \\ close  b places  Space mark  q quit"
    } else if app.clipboard.is_some() {
        ": commands  ? help  P review  p paste  u clear  g jump  \\ split  q quit"
    } else if !app.marked.is_empty() {
        ": commands  ? help  y copy  x cut  M rename  u clear  Space mark  q quit"
    } else if !app.filter.is_empty() {
        ": commands  ? help  / change filter  ; pick  f find  . hidden  q quit"
    } else if app.details {
        ": commands  ? help  Z panes  ; pick  s sort  . hidden  Space mark  V view  q quit"
    } else {
        ": commands  ? help  ; pick  / filter  f find  Z details  \\ split  Space mark  V view  g jump  q quit"
    };
    key_hints(frame, keys, legend);
}

pub(super) fn key_hints(frame: &mut Frame, keys: Rect, legend: &str) {
    let mut hints = Line::default();
    for hint in legend.split("  ") {
        if let Some((key, action)) = hint.split_once(' ') {
            if hints.width() + cells(hint) + 2 > usize::from(keys.width) {
                break;
            }
            hints.push_span(Span::raw(format!(" {key} ")).fg(gold()).bg(panel()).bold());
            hints.push_span(Span::raw(format!("{action} ")).fg(muted()));
        }
    }
    frame.render_widget(hints, keys);
}

pub fn preview<'a>(app: &'a App, picture: Option<&'a str>, rect: Rect) -> Paragraph<'a> {
    let Some(item) = app.current() else {
        return Paragraph::new(" Select an entry").fg(muted());
    };
    let lines = picture
        .unwrap_or(&app.preview)
        .lines()
        .take(usize::from(rect.height.saturating_sub(2)))
        .enumerate()
        .map(|(i, text)| {
            if i == 0 {
                return Line::from(format!(" {text}")).fg(category(item).1).bold();
            }
            let gutter = if i < 2 || !item.regular || rect.width < 32 {
                " ".into()
            } else {
                format!(" {:>2}  ", i - 1)
            };
            let body = if text.starts_with('#') {
                Span::raw(text).fg(sky()).bold()
            } else {
                Span::raw(text).fg(ink())
            };
            Line::from(vec![Span::raw(gutter).fg(muted()), body])
        })
        .collect::<Vec<_>>();
    Paragraph::new(lines)
}
