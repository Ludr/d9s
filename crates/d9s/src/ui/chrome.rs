//! The frame around every screen, k9s style: a header with engine info, key hints and the
//! logo; the screen itself inside a bordered box titled with its name, row count and filter;
//! breadcrumbs and the prompt or status line at the bottom.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::ui::keys::{self, Hint};
use crate::ui::table::truncate_to_width;

/// `unix:///Users/me/.colima/…` → `unix://~/.colima/…`
fn home_to_tilde(host: &str) -> String {
    match dirs::home_dir().and_then(|h| h.to_str().map(str::to_owned)) {
        Some(home) if !home.is_empty() && home != "/" => host.replacen(&home, "~", 1),
        _ => host.to_string(),
    }
}

/// Terminals at least this tall get the big header.
pub const BIG_MIN_HEIGHT: u16 = 25;
const BIG_HEADER_ROWS: u16 = 6;
const INFO_WIDTH: u16 = 48;
/// Label column (" Context: ") plus the gap kept before the hints.
const LABEL_WIDTH: usize = 10;
const GAP: usize = 2;
/// Narrowest hint area worth showing next to the logo.
const MIN_HINTS_WIDTH: u16 = 30;

pub const ORANGE: Color = Color::Indexed(208);
pub const BLUE: Color = Color::Indexed(33);

const LOGO: [&str; 5] = [
    r" ____   ___       ",
    r"|  _ \ / _ \ ___  ",
    r"| | | | (_) / __| ",
    r"| |_| |\__, \__ \ ",
    r"|____/   /_/|___/ ",
];

pub struct Areas {
    pub header: Rect,
    /// Empty unless a prompt is open.
    pub prompt: Rect,
    /// The bordered box; the screen draws into `inner`.
    pub frame: Rect,
    pub inner: Rect,
    pub footer: Rect,
    pub big: bool,
}

/// `prompt`: a `:` or `/` prompt is open, so a box for it goes between header and view.
pub fn areas(area: Rect, prompt: bool) -> Areas {
    let big = area.height >= BIG_MIN_HEIGHT;
    let rows = if big { BIG_HEADER_ROWS } else { 1 };
    let [header, prompt, frame, footer] = Layout::vertical([
        Constraint::Length(rows),
        Constraint::Length(if prompt { 3 } else { 0 }),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(area);
    Areas {
        header,
        prompt,
        frame,
        inner: frame_block(Line::default()).inner(frame),
        footer,
        big,
    }
}

fn frame_block(title: Line<'_>) -> Block<'_> {
    frame_block_colored(title, BLUE)
}

fn frame_block_colored(title: Line<'_>, color: Color) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Plain)
        .border_style(Style::new().fg(color))
        .title(title.alignment(Alignment::Center))
}

/// The bordered box around the screen; `count` and `filter` only for lists. `bulk`: the bulk
/// label and totals, drawn after the filter; `true` makes the border orange (bulk mode).
pub fn render_frame(
    f: &mut Frame,
    area: Rect,
    title: &str,
    count: Option<usize>,
    filter: &str,
    bulk: Option<(Line<'static>, bool)>,
) {
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(title.to_string(), Style::new().cyan().bold()),
    ];
    if let Some(n) = count {
        spans.push(Span::styled(format!("[{n}]"), Style::new().white().bold()));
    }
    if !filter.is_empty() {
        spans.push(Span::styled(
            format!(" </{filter}>"),
            Style::new().magenta().bold(),
        ));
    }
    spans.push(Span::raw(" "));
    let color = if bulk.as_ref().is_some_and(|b| b.1) {
        ORANGE
    } else {
        BLUE
    };
    if let Some((b, _)) = bulk {
        spans.push(Span::styled("─", Style::new().fg(color)));
        spans.extend(b.spans);
    }
    f.render_widget(frame_block_colored(Line::from(spans), color), area);
}

/// The open `:` command or `/` filter prompt, boxed like k9s: the typed text, a cursor, and
/// (for commands) the matching view names.
pub fn render_prompt(f: &mut Frame, area: Rect, sigil: char, text: &str, suggestions: &[&str]) {
    let color = if sigil == '/' { Color::Magenta } else { ORANGE };
    let mut spans = vec![
        Span::styled(format!(" {sigil}"), Style::new().fg(color).bold()),
        Span::styled(text.to_string(), Style::new().white().bold()),
        Span::styled("█", Style::new().fg(color)),
    ];
    if !suggestions.is_empty() {
        spans.push(Span::styled(
            format!("   {}", suggestions.join("  ")),
            Style::new().dark_gray(),
        ));
    }
    let block = Block::bordered()
        .border_type(BorderType::Plain)
        .border_style(Style::new().fg(color));
    f.render_widget(Paragraph::new(Line::from(spans)).block(block), area);
}

/// What the header shows about the engine.
pub struct Info<'a> {
    pub context: &'a str,
    pub host: &'a str,
    pub docker: &'a str,
    pub status: Span<'static>,
}

/// One line for short terminals.
pub fn render_compact_header(f: &mut Frame, area: Rect, info: &Info) {
    let sep = || Span::styled(" │ ", Style::new().dark_gray());
    let mut spans = vec![
        Span::styled(" d9s", Style::new().fg(ORANGE).bold()),
        sep(),
        Span::raw("ctx: "),
        Span::styled(info.context.to_string(), Style::new().bold().yellow()),
        sep(),
        Span::raw(info.host.to_string()),
        sep(),
        info.status.clone(),
    ];
    if !info.docker.is_empty() {
        spans.push(sep());
        spans.push(Span::raw(format!("Docker {}", info.docker)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Info on the left, key hints in the middle, the logo on the right (dropped first when narrow).
pub fn render_big_header(f: &mut Frame, area: Rect, info: &Info, hints: &[Hint]) {
    let logo_w = LOGO[0].width() as u16;
    let info_w = INFO_WIDTH.min(area.width / 2);
    let show_logo = area.width >= info_w + MIN_HINTS_WIDTH + logo_w;
    let [info_area, hints_area, logo_area] = Layout::horizontal([
        Constraint::Length(info_w),
        Constraint::Fill(1),
        Constraint::Length(if show_logo { logo_w } else { 0 }),
    ])
    .areas(area);

    // values are cut so a gap always separates them from the hints
    let room = (info_w as usize).saturating_sub(LABEL_WIDTH + GAP);
    let row = |label: &str, mut value: Span<'static>| {
        value.content = truncate_to_width(&value.content, room).into();
        Line::from(vec![
            Span::styled(format!(" {label:<9}"), Style::new().fg(ORANGE).bold()),
            value,
        ])
    };
    let lines = vec![
        row(
            "Context:",
            Span::styled(info.context.to_string(), Style::new().white().bold()),
        ),
        row("Engine:", Span::raw(home_to_tilde(info.host))),
        row(
            "Docker:",
            Span::raw(
                if info.docker.is_empty() {
                    "-"
                } else {
                    info.docker
                }
                .to_string(),
            ),
        ),
        row("Status:", info.status.clone()),
        row("d9s:", Span::raw(env!("CARGO_PKG_VERSION"))),
    ];
    f.render_widget(Paragraph::new(lines), info_area);

    render_hint_columns(f, hints_area, hints);

    if show_logo {
        let logo: Vec<Line> = LOGO
            .iter()
            .map(|l| Line::from(Span::styled(*l, Style::new().fg(ORANGE).bold())))
            .collect();
        f.render_widget(Paragraph::new(logo), logo_area);
    }
}

/// Hints in columns of `area.height` rows, as many columns as fit.
fn render_hint_columns(f: &mut Frame, area: Rect, hints: &[Hint]) {
    let per_col = area.height.max(1) as usize;
    let mut x = area.x;
    for col in hints.chunks(per_col) {
        let kw = col.iter().map(|(k, _)| k.width() + 2).max().unwrap_or(0);
        let dw = col.iter().map(|(_, d)| d.width()).max().unwrap_or(0);
        let w = (kw + 1 + dw + 3) as u16;
        if x + w > area.right() {
            break;
        }
        let lines: Vec<Line> = col
            .iter()
            .map(|(k, d)| {
                Line::from(vec![
                    Span::styled(
                        format!("{:<kw$} ", format!("<{k}>")),
                        Style::new().fg(BLUE).bold(),
                    ),
                    Span::styled(d.to_string(), Style::new().dark_gray()),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), Rect::new(x, area.y, w, area.height));
        x += w;
    }
}

/// The screen's hints followed by the global ones.
pub fn all_hints(screen: &crate::ui::app::Screen, bulk_mode: bool) -> Vec<Hint> {
    keys::hints(screen, bulk_mode)
        .into_iter()
        .chain(keys::GLOBAL.iter().copied())
        .collect()
}

/// Breadcrumbs as k9s-style tags, the current one highlighted.
pub fn crumbs(titles: &[String]) -> Vec<Span<'static>> {
    let last = titles.len().saturating_sub(1);
    let mut spans = vec![Span::raw(" ")];
    for (i, t) in titles.iter().enumerate() {
        let style = if i == last {
            Style::new().fg(Color::Black).bg(ORANGE).bold()
        } else {
            Style::new().fg(Color::White).bg(Color::Indexed(24))
        };
        spans.push(Span::styled(format!(" <{t}> "), style));
        spans.push(Span::raw(" "));
    }
    spans
}

/// Hints as one line, for the footer of short terminals.
pub fn hint_spans(hints: &[Hint]) -> Vec<Span<'static>> {
    let mut spans = vec![];
    for (k, d) in hints {
        spans.push(Span::styled(
            format!(" <{k}>"),
            Style::new().fg(BLUE).bold(),
        ));
        spans.push(Span::styled(format!(" {d}"), Style::new().dark_gray()));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corner(bulk: Option<(Line<'static>, bool)>) -> (Color, String) {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 5)).unwrap();
        t.draw(|f| render_frame(f, f.area(), "compose", Some(3), "", bulk.clone()))
            .unwrap();
        let b = t.backend().buffer().clone();
        let top: String = (0..40).map(|x| b[(x, 0)].symbol().to_string()).collect();
        (b[(0, 0)].fg, top)
    }

    #[test]
    fn bulk_frame_is_orange_and_labelled() {
        let (fg, top) = corner(Some((Line::from(" BULK "), true)));
        assert_eq!(fg, ORANGE);
        assert!(top.contains("BULK"), "{top}");
        let (fg, top) = corner(None);
        assert_eq!(fg, BLUE);
        assert!(!top.contains("BULK"), "{top}");
    }
}
