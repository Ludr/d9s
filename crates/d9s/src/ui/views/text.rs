//! Scrollable, searchable text: summaries, raw JSON, logs, command output.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::ui::views::container_detail::Summary;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextState {
    /// First visible line; `usize::MAX` means "bottom".
    pub scroll: usize,
    pub search: String,
    pub wrap: bool,
    /// Stick to the bottom as lines arrive (command output).
    pub follow: bool,
}

pub fn plain(l: &Line) -> String {
    l.spans.iter().map(|s| s.content.as_ref()).collect()
}

/// Index of the next line containing `needle` (case-insensitive), searching from `from`.
pub fn find(lines: &[String], from: usize, needle: &str, forward: bool) -> Option<usize> {
    if needle.is_empty() || lines.is_empty() {
        return None;
    }
    let n = needle.to_lowercase();
    let len = lines.len();
    let start = from.min(len - 1);
    (0..len)
        .map(|i| {
            if forward {
                (start + i) % len
            } else {
                (start + len - i) % len
            }
        })
        .find(|&i| lines[i].to_lowercase().contains(&n))
}

/// With wrapping, where to start so the last line ends on the bottom row: the index of the first
/// line shown and how many of its wrapped rows to skip. `rows_from_end` yields each line's
/// wrapped height, last line first.
pub fn bottom_window(
    len: usize,
    rows_from_end: impl Iterator<Item = usize>,
    height: usize,
) -> (usize, u16) {
    let mut rows = 0;
    for (i, h) in rows_from_end.enumerate() {
        if rows + h >= height {
            return (len - 1 - i, (rows + h - height) as u16);
        }
        rows += h;
    }
    (0, 0)
}

/// Rows `line` takes when wrapped to `width`.
pub fn wrapped_rows(line: &Line, width: u16) -> usize {
    Paragraph::new(line.clone())
        .wrap(Wrap { trim: false })
        .line_count(width)
        .max(1)
}

pub fn render_text(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>, st: &mut TextState) {
    let height = area.height as usize;
    let max_scroll = lines.len().saturating_sub(height);
    let mut skip_rows = 0;
    if st.follow && st.wrap {
        let rows = lines.iter().rev().map(|l| wrapped_rows(l, area.width));
        (st.scroll, skip_rows) = bottom_window(lines.len(), rows, height);
    } else if st.follow {
        st.scroll = max_scroll;
    }
    // Wrapped lines can take several rows, so the wrapped window may start past `max_scroll`.
    let limit = if st.wrap {
        lines.len().saturating_sub(1)
    } else {
        max_scroll
    };
    st.scroll = st.scroll.min(limit);
    let needle = st.search.to_lowercase();
    let visible: Vec<Line> = lines
        .into_iter()
        .skip(st.scroll)
        .take(height)
        .map(|l| {
            if !needle.is_empty() && plain(&l).to_lowercase().contains(&needle) {
                l.style(Style::new().bg(Color::Rgb(70, 60, 0)))
            } else {
                l
            }
        })
        .collect();
    let mut p = Paragraph::new(visible);
    if st.wrap {
        p = p.wrap(Wrap { trim: false }).scroll((skip_rows, 0));
    }
    f.render_widget(p, area);
}

pub fn summary_lines(s: &Summary) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (title, rows) in &s.sections {
        out.push(Line::from(Span::styled(
            title.clone(),
            Style::new().fg(Color::Cyan).bold(),
        )));
        if rows.is_empty() {
            out.push(Line::from(Span::styled(
                "  -",
                Style::new().fg(Color::DarkGray),
            )));
        }
        let w = rows
            .iter()
            .map(|(k, _)| k.chars().count())
            .max()
            .unwrap_or(0)
            .min(40);
        for (k, v) in rows {
            out.push(Line::from(vec![
                Span::styled(format!("  {k:<w$}  "), Style::new().fg(Color::Yellow)),
                Span::raw(v.clone()),
            ]));
        }
        out.push(Line::default());
    }
    out
}

/// Pretty JSON with keys, strings, numbers and literals coloured.
pub fn json_lines(raw: &str) -> Vec<Line<'static>> {
    raw.lines().map(json_line).collect()
}

fn json_line(l: &str) -> Line<'static> {
    let indent_len = l.len() - l.trim_start().len();
    let (indent, rest) = l.split_at(indent_len);
    let mut spans = vec![Span::raw(indent.to_string())];
    let value = if rest.starts_with('"') {
        match find_key_end(rest) {
            Some(end) => {
                spans.push(Span::styled(
                    rest[..end].to_string(),
                    Style::new().fg(Color::Cyan),
                ));
                spans.push(Span::raw(": "));
                rest[end..].trim_start_matches(':').trim_start()
            }
            None => rest,
        }
    } else {
        rest
    };
    let (body, comma) = value
        .strip_suffix(',')
        .map(|v| (v, ","))
        .unwrap_or((value, ""));
    let style = if body.starts_with('"') {
        Style::new().fg(Color::Green)
    } else if body.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
        Style::new().fg(Color::Magenta)
    } else if matches!(body, "true" | "false" | "null") {
        Style::new().fg(Color::Yellow)
    } else {
        Style::new()
    };
    spans.push(Span::styled(body.to_string(), style));
    spans.push(Span::raw(comma));
    Line::from(spans)
}

/// For `"key": value`, the byte index just after the closing quote of the key.
fn find_key_end(s: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => {
                let after = &s[i + 1..];
                return after.starts_with(':').then_some(i + 1);
            }
            _ => escaped = false,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_wraps_and_ignores_case() {
        let l: Vec<String> = ["a", "Foo", "b", "foo"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(find(&l, 0, "foo", true), Some(1));
        assert_eq!(find(&l, 2, "foo", true), Some(3));
        assert_eq!(find(&l, 0, "foo", false), Some(3));
        assert_eq!(find(&l, 0, "zzz", true), None);
    }

    #[test]
    fn json_key_value_split() {
        let l = json_line(r#"  "Name": "/web","#);
        assert_eq!(plain(&l), r#"  "Name": "/web","#);
        assert_eq!(l.spans[1].content, "\"Name\"");
    }
}
