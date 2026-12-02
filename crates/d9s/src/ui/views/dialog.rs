use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};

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
            checkboxes: vec![],
            focused_yes: false,
            focus: 0,
            on_confirm,
        }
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
        let height = (self.body.len() + self.checkboxes.len() + 6) as u16;
        let [v] = Layout::vertical([Constraint::Length(height)])
            .flex(Flex::Center)
            .areas(area);
        let [r] = Layout::horizontal([Constraint::Percentage(60)])
            .flex(Flex::Center)
            .areas(v);
        f.render_widget(Clear, r);
        let mut lines: Vec<Line> = self.body.iter().map(|b| Line::from(b.as_str())).collect();
        lines.push(Line::default());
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
        lines.push(Line::from(vec![
            btn("Cancel", !self.focused_yes),
            Span::raw("   "),
            btn("OK", self.focused_yes),
        ]));
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Line::from(format!(" {} ", self.title.trim())).centered())
            .border_style(Style::new().red());
        f.render_widget(
            Paragraph::new(lines)
                .block(block)
                .wrap(Wrap { trim: false }),
            r,
        );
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
