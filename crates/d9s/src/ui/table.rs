use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Cell, Row, Table, TableState};
use unicode_width::UnicodeWidthChar;

/// One row of a resource list.
#[derive(Debug, Clone, PartialEq)]
pub struct ListRow {
    pub id: String,
    pub cells: Vec<String>,
    pub style: Style,
}

/// What a list view shows.
#[derive(Debug, Clone, Default)]
pub struct ListSpec {
    pub headers: Vec<&'static str>,
    pub widths: Vec<Constraint>,
    pub rows: Vec<ListRow>,
}

/// Truncate to a display width, ending in `…` when cut.
pub fn truncate_to_width(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let total: usize = s.chars().map(|c| c.width().unwrap_or(0)).sum();
    if total <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > width - 1 {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// Case-insensitive subsequence match.
pub fn fuzzy_match(haystack: &str, needle: &str) -> bool {
    let mut h = haystack.chars().flat_map(char::to_lowercase);
    needle
        .chars()
        .flat_map(char::to_lowercase)
        .all(|n| h.any(|c| c == n))
}

pub fn filter_rows(rows: Vec<ListRow>, filter: &str) -> Vec<ListRow> {
    if filter.is_empty() {
        return rows;
    }
    rows.into_iter()
        .filter(|r| fuzzy_match(&r.cells.join(" "), filter))
        .collect()
}

/// Returns the index of the first visible row.
pub fn render_table(f: &mut Frame, area: Rect, spec: &ListSpec, selected: usize) -> usize {
    let cols = Layout::horizontal(spec.widths.clone())
        .spacing(1)
        .split(Rect { height: 1, ..area });
    let width_of = |i: usize| cols.get(i).map(|r| r.width as usize).unwrap_or(0);
    let header =
        Row::new(spec.headers.iter().map(|h| Cell::from(*h))).style(Style::new().bold().cyan());
    let rows = spec.rows.iter().map(|r| {
        Row::new(
            r.cells
                .iter()
                .enumerate()
                .map(|(i, c)| Cell::from(truncate_to_width(c, width_of(i)))),
        )
        .style(r.style)
    });
    let table = Table::new(rows, spec.widths.clone())
        .header(header)
        .column_spacing(1)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut state =
        TableState::default().with_selected((!spec.rows.is_empty()).then_some(selected));
    f.render_stateful_widget(table, area, &mut state);
    state.offset()
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn truncate_cjk_and_emoji_by_width() {
        let t = truncate_to_width("コンテナ名前", 7);
        assert_eq!(t, "コンテ…");
        assert!(t.width() <= 7);
        let e = truncate_to_width("🐳🐳🐳🐳", 5);
        assert!(e.width() <= 5 && e.ends_with('…'), "{e}");
        assert_eq!(truncate_to_width("short", 10), "short");
        assert_eq!(truncate_to_width("abc", 0), "");
    }

    #[test]
    fn fuzzy_match_case_insensitive_subsequence() {
        assert!(fuzzy_match("shop-web-1", "SW1"));
        assert!(fuzzy_match("postgres", "pgs"));
        assert!(!fuzzy_match("postgres", "pgx"));
        assert!(fuzzy_match("anything", ""));
    }
}
