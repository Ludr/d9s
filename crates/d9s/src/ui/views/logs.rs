//! The logs screen: a bounded buffer of lines with follow, timestamps, wrap and search.

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::ui::app::{App, Effect, LogTarget};

pub const MAX_LINES: usize = 10_000;
pub const MAX_LINE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct LogLine {
    /// Service name for project logs.
    pub prefix: Option<String>,
    pub stderr: bool,
    pub ts: Option<String>,
    pub text: String,
}

/// Ring buffer of the most recent lines.
#[derive(Debug, Default)]
pub struct LogBuffer {
    lines: VecDeque<LogLine>,
}

impl LogBuffer {
    pub fn push(&mut self, mut l: LogLine) {
        if l.text.len() > MAX_LINE_BYTES {
            let mut cut = MAX_LINE_BYTES;
            while !l.text.is_char_boundary(cut) {
                cut -= 1;
            }
            l.text.truncate(cut);
            l.text.push('…');
        }
        if self.lines.len() == MAX_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(l);
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &LogLine> + ExactSizeIterator {
        self.lines.iter()
    }
}

#[derive(Debug)]
pub struct LogsState {
    pub target: LogTarget,
    /// Lines from streams of an older generation are dropped.
    pub generation: u64,
    pub buf: LogBuffer,
    pub follow: bool,
    pub timestamps: bool,
}

const PALETTE: [Color; 6] = [
    Color::Cyan,
    Color::Magenta,
    Color::Yellow,
    Color::Blue,
    Color::Green,
    Color::LightRed,
];

fn prefix_color(p: &str) -> Color {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.hash(&mut h);
    PALETTE[(h.finish() % PALETTE.len() as u64) as usize]
}

pub fn styled(l: &LogLine, timestamps: bool) -> Line<'static> {
    let mut spans = Vec::with_capacity(3);
    if timestamps && let Some(ts) = &l.ts {
        spans.push(Span::styled(
            format!("{ts} "),
            Style::new().fg(Color::DarkGray),
        ));
    }
    if let Some(p) = &l.prefix {
        spans.push(Span::styled(
            format!("{p} | "),
            Style::new().fg(prefix_color(p)),
        ));
    }
    let style = if l.stderr {
        Style::new().fg(Color::LightRed)
    } else {
        Style::new()
    };
    spans.push(Span::styled(l.text.clone(), style));
    Line::from(spans)
}

/// All lines (for search).
pub fn all_lines(st: &LogsState) -> Vec<Line<'static>> {
    st.buf.iter().map(|l| styled(l, st.timestamps)).collect()
}

/// Renders only the visible window, so a full buffer stays cheap.
pub fn render(app: &mut App, f: &mut Frame, area: Rect) {
    let Some(st) = app.logs.as_ref() else { return };
    let height = area.height as usize;
    let len = st.buf.len();
    let max_scroll = len.saturating_sub(height);
    let mut skip_rows = 0;
    if st.follow && app.text.wrap {
        let rows = st
            .buf
            .iter()
            .rev()
            .map(|l| super::text::wrapped_rows(&styled(l, st.timestamps), area.width));
        (app.text.scroll, skip_rows) = super::text::bottom_window(len, rows, height);
    } else {
        if st.follow {
            app.text.scroll = max_scroll;
        }
        app.text.scroll = app.text.scroll.min(max_scroll);
    }
    let needle = app.text.search.to_lowercase();
    let mut lines: Vec<Line> = st
        .buf
        .iter()
        .skip(app.text.scroll)
        .take(height)
        .map(|l| {
            let line = styled(l, st.timestamps);
            if !needle.is_empty() && l.text.to_lowercase().contains(&needle) {
                line.style(Style::new().bg(Color::Rgb(70, 60, 0)))
            } else {
                line
            }
        })
        .collect();
    if st.buf.is_empty() {
        lines.push(Line::from(Span::styled(
            "waiting for log output…",
            Style::new().fg(Color::DarkGray),
        )));
    }
    let mut p = Paragraph::new(lines);
    if app.text.wrap {
        p = p.wrap(Wrap { trim: false }).scroll((skip_rows, 0));
    }
    f.render_widget(p, area);
}

pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    let st = app.logs.as_mut()?;
    match k.code {
        KeyCode::Char('f') => {
            st.follow = !st.follow;
            Some(Effect::None)
        }
        KeyCode::Char('t') => {
            st.timestamps = !st.timestamps;
            Some(Effect::None)
        }
        KeyCode::Char('w') => {
            app.text.wrap = !app.text.wrap;
            Some(Effect::None)
        }
        KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp | KeyCode::Home | KeyCode::Char('g') => {
            st.follow = false;
            None // the shared text keys do the scrolling
        }
        KeyCode::End | KeyCode::Char('G') => {
            st.follow = true;
            Some(Effect::None)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::{ContainerRow, StoreUpdate};
    use crate::ui::app::{App, LogTarget, Request, Screen};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::time::Instant;

    fn line(t: &str) -> LogLine {
        LogLine {
            prefix: None,
            stderr: false,
            ts: None,
            text: t.into(),
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn logs_app() -> App {
        let mut a = App::new(&Config::default());
        a.on_update(StoreUpdate::ReplaceContainers(vec![ContainerRow {
            id: "c1".into(),
            name: "web".into(),
            state: "running".into(),
            ..Default::default()
        }]));
        a.push(Screen::Logs(LogTarget::Container("c1".into())));
        a
    }

    fn feed(a: &mut App, l: LogLine) {
        let g = a.logs.as_ref().unwrap().generation;
        a.on_log(g, l);
    }

    #[test]
    fn buffer_caps_at_10000() {
        let mut b = LogBuffer::default();
        for i in 0..10_050 {
            b.push(line(&format!("line {i}")));
        }
        assert_eq!(b.len(), 10_000);
        assert_eq!(b.iter().next().unwrap().text, "line 50");
    }

    #[test]
    fn long_line_truncated() {
        let mut b = LogBuffer::default();
        b.push(line(&"x".repeat(1_000_000)));
        let t = &b.iter().next().unwrap().text;
        assert!(
            t.len() <= MAX_LINE_BYTES + 3 && t.ends_with('…'),
            "{}",
            t.len()
        );
    }

    #[test]
    fn opening_logs_requests_stream_and_closing_stops_it() {
        let mut a = logs_app();
        let reqs = a.take_requests();
        assert!(
            matches!(&reqs[..], [Request::StartLogs { ids, .. }] if ids == &vec![("c1".to_string(), None)]),
            "{reqs:?}"
        );
        a.handle_key(key('q'));
        assert!(matches!(&a.take_requests()[..], [Request::StopLogs]));
    }

    #[test]
    fn stale_generation_lines_ignored() {
        let mut a = logs_app();
        let g = a.logs.as_ref().unwrap().generation;
        a.on_log(g + 100, line("old"));
        assert_eq!(a.logs.as_ref().unwrap().buf.len(), 0);
    }

    #[test]
    fn scroll_up_pauses_follow() {
        let mut a = logs_app();
        for i in 0..200 {
            feed(&mut a, line(&format!("l{i}")));
        }
        crate::ui::testing::render_to_string(&mut a, 80, 20);
        assert!(a.logs.as_ref().unwrap().follow);
        a.handle_key(key('k'));
        assert!(!a.logs.as_ref().unwrap().follow);
        let t = crate::ui::testing::render_to_string(&mut a, 80, 20);
        assert!(!t.contains("l199"), "scrolled up by one, last line hidden");
        a.handle_key(key('f'));
        assert!(a.logs.as_ref().unwrap().follow);
        let t = crate::ui::testing::render_to_string(&mut a, 80, 20);
        assert!(t.contains("l199"));
    }

    #[test]
    fn wrapped_follow_shows_the_newest_line() {
        let mut a = logs_app();
        for i in 0..30 {
            feed(&mut a, line(&format!("{} END{i}", "word ".repeat(30))));
        }
        a.handle_key(key('w'));
        let t = crate::ui::testing::render_to_string(&mut a, 60, 12);
        assert!(t.contains("END29"), "newest line hidden:\n{t}");
    }

    #[test]
    fn wrapped_text_view_follows_the_bottom() {
        use crate::ui::views::text::{TextState, render_text};
        let lines: Vec<ratatui::text::Line<'static>> = (0..30)
            .map(|i| format!("{} END{i}", "word ".repeat(30)).into())
            .collect();
        let mut st = TextState {
            wrap: true,
            follow: true,
            ..Default::default()
        };
        let backend = ratatui::backend::TestBackend::new(60, 12);
        let mut term = ratatui::Terminal::new(backend).unwrap();
        term.draw(|f| render_text(f, f.area(), lines.clone(), &mut st))
            .unwrap();
        let t = format!("{:?}", term.backend().buffer());
        assert!(t.contains("END29"), "newest line hidden:\n{t}");
    }

    #[test]
    fn toggles_f_t_w() {
        let mut a = logs_app();
        feed(
            &mut a,
            LogLine {
                prefix: None,
                stderr: false,
                ts: Some("2026-12-02T10:00:00Z".into()),
                text: "hello".into(),
            },
        );
        let t = crate::ui::testing::render_to_string(&mut a, 80, 10);
        assert!(!t.contains("2026-12-02T10:00:00Z"));
        a.handle_key(key('t'));
        let t = crate::ui::testing::render_to_string(&mut a, 80, 10);
        assert!(t.contains("2026-12-02T10:00:00Z"), "{t}");
        a.handle_key(key('w'));
        assert!(a.text.wrap);
        a.handle_key(key('f'));
        assert!(!a.logs.as_ref().unwrap().follow);
    }

    #[test]
    fn project_prefix_shown() {
        let mut a = logs_app();
        feed(
            &mut a,
            LogLine {
                prefix: Some("db".into()),
                stderr: true,
                ts: None,
                text: "ready".into(),
            },
        );
        let t = crate::ui::testing::render_to_string(&mut a, 80, 10);
        assert!(t.contains("db") && t.contains("ready"), "{t}");
    }

    #[test]
    fn container_removed_while_viewing_logs() {
        let mut a = logs_app();
        a.on_update(StoreUpdate::RemoveContainer("c1".into()));
        let t = crate::ui::testing::render_to_string(&mut a, 80, 10);
        assert!(t.contains("container no longer exists"), "{t}");
    }

    #[test]
    fn flood_does_not_block_render() {
        let mut a = logs_app();
        for i in 0..100_000 {
            feed(
                &mut a,
                line(&format!("flood line {i} with some text to make it longer")),
            );
        }
        let start = Instant::now();
        crate::ui::testing::render_to_string(&mut a, 200, 50);
        let limit = if cfg!(debug_assertions) { 100 } else { 16 };
        assert!(
            start.elapsed().as_millis() < limit,
            "render took {:?}",
            start.elapsed()
        );
    }
}
