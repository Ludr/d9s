use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

use unicode_width::UnicodeWidthStr;

use crate::docker::actions::Action;

/// What happens when a dialog is confirmed.
#[derive(Debug, Clone, PartialEq)]
pub enum DialogAction {
    /// Only used by tests.
    #[cfg_attr(not(test), allow(dead_code))]
    None,
    Dispatch(Action),
    /// Checkbox 0 (if present) is "force".
    RemoveContainer {
        id: String,
    },
    /// Checkbox 0 is "remove volumes", 1 is "remove images (local)".
    ComposeDown(Box<crate::store::compose::Project>),
    ForgetProject(crate::store::compose::ProjectKey),
    /// Checkbox 0 is "force".
    RemoveImage {
        reference: String,
    },
    /// Checkbox 0 is "force".
    RemoveVolume {
        name: String,
    },
    /// Checkbox 0: all unused images, 1: volumes. Holds the disk usage for the preview.
    Prune(Box<Option<crate::docker::df::DiskUsage>>),
    /// Quit d9s (asked while a bulk action runs).
    Quit,
    /// A bulk action on these projects; for down, checkboxes as in `ComposeDown`.
    Bulk(Box<crate::ui::bulk::Plan>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DialogOutcome {
    Pending,
    Cancelled,
    Confirmed,
}

/// A confirmation dialog. It opens with "Cancel" focused; checkboxes are above it.
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub title: String,
    pub body: Vec<String>,
    /// The body is a list: centered as one left-aligned block instead of line by line.
    pub body_is_list: bool,
    /// Names listed in columns under the body (bulk confirmations), scrolled by `names_scroll`
    /// rows with PageUp/PageDown.
    pub names: Vec<String>,
    pub names_scroll: usize,
    /// Rows of names the last render showed and had in all (for scrolling).
    names_page: std::cell::Cell<(usize, usize)>,
    pub checkboxes: Vec<(String, bool)>,
    pub focused_yes: bool,
    /// Index into checkboxes, or `checkboxes.len()` for the buttons.
    pub focus: usize,
    pub on_confirm: DialogAction,
}

impl Dialog {
    pub fn confirm(title: impl Into<String>, body: Vec<String>, on_confirm: DialogAction) -> Self {
        Self {
            title: title.into(),
            body,
            body_is_list: false,
            names: vec![],
            names_scroll: 0,
            names_page: std::cell::Cell::new((0, 0)),
            checkboxes: vec![],
            focused_yes: false,
            focus: 0,
            on_confirm,
        }
    }

    pub fn with_names(mut self, names: Vec<String>) -> Self {
        self.names = names;
        self
    }

    pub fn list_body(mut self) -> Self {
        self.body_is_list = true;
        self
    }

    pub fn with_checkbox(mut self, label: impl Into<String>) -> Self {
        self.checkboxes.push((label.into(), false));
        self.focus = self.checkboxes.len(); // stay on the buttons
        self
    }

    pub fn checked(&self, i: usize) -> bool {
        self.checkboxes.get(i).is_some_and(|c| c.1)
    }

    fn on_buttons(&self) -> bool {
        self.focus >= self.checkboxes.len()
    }

    pub fn handle_key(&mut self, k: KeyEvent) -> DialogOutcome {
        let (page, total) = self.names_page.get();
        match k.code {
            KeyCode::PageDown => {
                self.names_scroll =
                    (self.names_scroll + page.max(1)).min(total.saturating_sub(page));
                return DialogOutcome::Pending;
            }
            KeyCode::PageUp => {
                self.names_scroll = self.names_scroll.saturating_sub(page.max(1));
                return DialogOutcome::Pending;
            }
            _ => {}
        }
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('n') => {
                return DialogOutcome::Cancelled;
            }
            KeyCode::Enter if self.on_buttons() || self.checkboxes.is_empty() => {
                return if self.focused_yes {
                    DialogOutcome::Confirmed
                } else {
                    DialogOutcome::Cancelled
                };
            }
            KeyCode::Enter | KeyCode::Char(' ') if !self.on_buttons() => {
                let c = &mut self.checkboxes[self.focus];
                c.1 = !c.1;
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.focus = self.focus.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.focus = (self.focus + 1).min(self.checkboxes.len())
            }
            KeyCode::Tab if !self.on_buttons() => self.focus += 1,
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Tab
            | KeyCode::Char('h')
            | KeyCode::Char('l')
                if self.on_buttons() =>
            {
                self.focused_yes = !self.focused_yes;
            }
            _ => {}
        }
        DialogOutcome::Pending
    }

    pub fn render(&self, f: &mut Frame, area: Rect) {
        let pct = if self.names.is_empty() { 60 } else { 90 };
        let [wide] = Layout::horizontal([Constraint::Percentage(pct)])
            .flex(Flex::Center)
            .areas(area);
        // body lines wider than the box wrap: count the rows they take (plus one spare, as
        // word wrap can need more than the width alone says), so the buttons stay visible
        let inner = (wide.width.saturating_sub(2) as usize).max(1);
        let mut body_rows: usize = self
            .body
            .iter()
            .map(|b| b.width().div_ceil(inner).max(1))
            .sum();
        if body_rows > self.body.len() {
            body_rows += 1;
        }
        // everything but the names: body, blank, checkboxes, blank, buttons, borders
        let fixed = body_rows + self.checkboxes.len() + 3 + 2;
        let (names, title_note) = self.name_lines(
            wide.width.saturating_sub(2) as usize,
            (area.height as usize).saturating_sub(fixed + 1),
        );
        let extra = if names.is_empty() { 0 } else { names.len() + 1 };
        let height = ((fixed + extra) as u16).min(area.height);
        let [v] = Layout::vertical([Constraint::Length(height)])
            .flex(Flex::Center)
            .areas(area);
        let r = Rect {
            y: v.y,
            height: v.height,
            ..wide
        };
        f.render_widget(Clear, r);
        let block_w = self.body.iter().map(|b| b.width()).max().unwrap_or(0);
        let mut lines: Vec<Line> = self
            .body
            .iter()
            .map(|b| {
                if self.body_is_list {
                    // pad to the widest line so the block stays left-aligned when centered
                    Line::from(format!("{b}{}", " ".repeat(block_w - b.width()))).centered()
                } else {
                    Line::from(b.as_str()).centered()
                }
            })
            .collect();
        lines.push(Line::default());
        if !names.is_empty() {
            lines.extend(names);
            lines.push(Line::default());
        }
        for (i, (label, on)) in self.checkboxes.iter().enumerate() {
            let s = format!("[{}] {label}", if *on { "x" } else { " " });
            let style = if self.focus == i {
                Style::new().reversed()
            } else {
                Style::new()
            };
            lines.push(Line::from(Span::styled(s, style)));
        }
        lines.push(Line::default());
        let btn = |label: &'static str, active: bool| {
            let focused = self.on_buttons() && active;
            Span::styled(
                format!(" {label} "),
                if focused {
                    Style::new().reversed().bold()
                } else {
                    Style::new()
                },
            )
        };
        lines.push(
            Line::from(vec![
                btn("Cancel", !self.focused_yes),
                Span::raw("   "),
                btn("OK", self.focused_yes),
            ])
            .centered(),
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Line::from(format!(" {}{title_note} ", self.title.trim())).centered())
            .border_style(Style::new().red());
        f.render_widget(
            Paragraph::new(lines)
                .block(block)
                .wrap(Wrap { trim: false }),
            r,
        );
    }
}

impl Dialog {
    /// The names in columns (row by row) as wide as the longest name, at most `max_rows` rows
    /// from `names_scroll`, plus a title note when not all fit.
    fn name_lines(&self, width: usize, max_rows: usize) -> (Vec<Line<'static>>, String) {
        if self.names.is_empty() {
            return (vec![], String::new());
        }
        let col_w = self.names.iter().map(|n| n.width()).max().unwrap_or(0) + 3;
        // no empty columns: they would push a short list off center
        let cols = (width / col_w).clamp(1, self.names.len());
        let total = self.names.len().div_ceil(cols);
        let shown_rows = total.min(max_rows.max(1));
        let scroll = self.names_scroll.min(total - shown_rows);
        self.names_page.set((shown_rows, total));
        let lines = self
            .names
            .chunks(cols)
            .skip(scroll)
            .take(shown_rows)
            .map(|row| {
                let mut s: String = row
                    .iter()
                    .map(|n| format!("{n}{}", " ".repeat(col_w - n.width())))
                    .collect();
                // same width for every row, so the centered block stays aligned
                s.push_str(&" ".repeat((cols - row.len()) * col_w));
                Line::from(s).centered()
            })
            .collect();
        let note = if shown_rows < total {
            let shown = (self.names.len() - scroll * cols).min(shown_rows * cols);
            format!(" — {shown} of {} shown", self.names.len())
        } else {
            String::new()
        };
        (lines, note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn rendered(d: &Dialog, w: u16, h: u16) -> Vec<String> {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        t.draw(|f| d.render(f, f.area())).unwrap();
        let b = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| b[(x, y)].symbol().to_string()).collect())
            .collect()
    }

    #[test]
    fn opens_on_cancel_even_with_checkboxes() {
        let mut d =
            Dialog::confirm("Delete image", vec![], DialogAction::None).with_checkbox("force");
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOutcome::Cancelled);
        assert!(!d.checked(0), "enter didn't toggle the checkbox");
    }

    #[test]
    fn buttons_are_cancel_and_ok_and_title_is_centered() {
        let d = Dialog::confirm(
            "Delete image",
            vec!["Delete image x?".into()],
            DialogAction::None,
        );
        let lines = rendered(&d, 50, 12);
        let all = lines.join("\n");
        assert!(all.contains(" Cancel ") && all.contains(" OK "), "{all}");
        assert!(!all.contains(" No ") && !all.contains(" Yes "), "{all}");
        let top = lines
            .iter()
            .find(|l| l.contains("Delete image"))
            .expect("title row");
        let c: Vec<char> = top.chars().collect();
        let start = c.iter().position(|&x| x == '┌').unwrap();
        let end = c.iter().rposition(|&x| x == '┐').unwrap();
        let title: Vec<char> = " Delete image ".chars().collect();
        let ts = c
            .windows(title.len())
            .position(|w| w == title)
            .expect("title padded");
        let left = ts - start;
        let right = end - (ts + title.len());
        assert!(left.abs_diff(right) <= 1, "centered: {top:?}");
    }

    /// Columns left and right of `needle` inside the box on the row containing it.
    fn margins(lines: &[String], needle: &str) -> (usize, usize) {
        let row = lines.iter().find(|l| l.contains(needle)).expect(needle);
        let c: Vec<char> = row.chars().collect();
        let start = c.iter().position(|&x| x == '│').unwrap();
        let end = c.iter().rposition(|&x| x == '│').unwrap();
        let n: Vec<char> = needle.chars().collect();
        let at = c.windows(n.len()).position(|w| w == n).unwrap();
        (at - start - 1, end - (at + n.len()))
    }

    #[test]
    fn question_and_buttons_are_centered() {
        let d = Dialog::confirm(
            "Delete container",
            vec!["Delete container traefik?".into()],
            DialogAction::None,
        )
        .with_checkbox("force");
        let lines = rendered(&d, 60, 14);
        for needle in ["Delete container traefik?", "Cancel     OK"] {
            let (l, r) = margins(&lines, needle);
            assert!(
                l.abs_diff(r) <= 1,
                "{needle:?} centered: {l} vs {r}\n{}",
                lines.join("\n")
            );
        }
    }

    #[test]
    fn list_body_stays_left_aligned() {
        let d = Dialog::confirm(
            "Prune",
            vec!["stopped containers: 2".into(), "volumes: kept".into()],
            DialogAction::None,
        )
        .list_body();
        let lines = rendered(&d, 60, 12);
        let char_col = |n: &str| {
            let row = lines.iter().find(|l| l.contains(n)).unwrap();
            row[..row.find(n).unwrap()].chars().count()
        };
        assert_eq!(
            char_col("stopped containers"),
            char_col("volumes: kept"),
            "rows start in the same column"
        );
        let (l, r) = margins(&lines, "stopped containers: 2");
        assert!(l.abs_diff(r) <= 1, "block centered: {l} vs {r}");
    }

    #[test]
    fn names_fill_columns_and_scroll() {
        let names: Vec<String> = (0..60).map(|i| format!("global-dtt-dec-{i:02}b")).collect();
        let mut d = Dialog::confirm(
            "Bulk down (60 projects)",
            vec!["Down 60 projects?".into()],
            DialogAction::None,
        )
        .with_names(names);
        let lines = rendered(&d, 100, 20);
        let all = lines.join("\n");
        assert!(all.contains("of 60 shown"), "{all}");
        let row = lines
            .iter()
            .find(|l| l.contains("global-dtt-dec-00b"))
            .expect("first name");
        assert_eq!(row.matches("global-dtt-dec-").count(), 4, "{row}");
        assert!(row.contains("global-dtt-dec-03b"), "row-major: {row}");
        d.handle_key(k(KeyCode::PageDown));
        let all = rendered(&d, 100, 20).join("\n");
        assert!(!all.contains("global-dtt-dec-00b"), "scrolled: {all}");
        assert_eq!(
            d.handle_key(k(KeyCode::Enter)),
            DialogOutcome::Cancelled,
            "still on Cancel"
        );
    }

    #[test]
    fn buttons_stay_visible_when_the_body_wraps() {
        let d = Dialog::confirm(
            "Quit",
            vec!["A bulk down is still running (40 running, 20 queued). Quit anyway?".into()],
            DialogAction::Quit,
        );
        let all = rendered(&d, 80, 20).join("\n");
        assert!(all.contains("Cancel") && all.contains("OK"), "{all}");
    }

    #[test]
    fn few_names_show_without_scrolling() {
        let d = Dialog::confirm("Bulk up (3 projects)", vec![], DialogAction::None)
            .with_names(vec!["a".into(), "b".into(), "c".into()]);
        let all = rendered(&d, 100, 20).join("\n");
        assert!(!all.contains("shown"), "{all}");
        assert!(all.contains("Bulk up (3 projects)"));
        let lines = rendered(&d, 100, 20);
        let (l, r) = margins(&lines, "a   b   c");
        assert!(l.abs_diff(r) <= 3, "one short row is centered: {l} vs {r}");
    }

    #[test]
    fn enter_defaults_to_no() {
        let mut d = Dialog::confirm("Delete?", vec![], DialogAction::None);
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOutcome::Cancelled);
    }

    #[test]
    fn toggle_to_yes_then_enter_confirms() {
        let mut d = Dialog::confirm("Delete?", vec![], DialogAction::None);
        d.handle_key(k(KeyCode::Right));
        assert_eq!(d.handle_key(k(KeyCode::Enter)), DialogOutcome::Confirmed);
    }

    #[test]
    fn checkbox_space_toggles_and_down_reaches_buttons() {
        let mut d = Dialog::confirm("Down", vec![], DialogAction::None)
            .with_checkbox("remove volumes (-v)");
        assert!(!d.checked(0));
        d.handle_key(k(KeyCode::Up));
        d.handle_key(k(KeyCode::Char(' ')));
        assert!(d.checked(0));
        d.handle_key(k(KeyCode::Down));
        assert_eq!(
            d.handle_key(k(KeyCode::Enter)),
            DialogOutcome::Cancelled,
            "buttons still default to Cancel"
        );
    }
}
