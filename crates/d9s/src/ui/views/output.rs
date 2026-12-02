//! Output of Compose CLI commands, streamed into a panel that outlives the screen.

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::ui::views::logs::{LogBuffer, LogLine};

#[derive(Debug)]
pub struct OutputPanel {
    pub title: String,
    pub lines: LogBuffer,
    pub running: bool,
    /// `None` while running.
    pub ok: Option<bool>,
}

impl OutputPanel {
    pub fn new(title: String) -> Self {
        Self {
            title,
            lines: LogBuffer::default(),
            running: true,
            ok: None,
        }
    }

    pub fn push(&mut self, text: String) {
        self.lines.push(LogLine {
            prefix: None,
            stderr: false,
            ts: None,
            text,
        });
    }

    pub fn finish(&mut self, r: &Result<(), String>) {
        self.running = false;
        self.ok = Some(r.is_ok());
        if let Err(e) = r {
            self.push(format!("error: {e}"));
        }
    }

    pub fn text_lines(&self) -> Vec<Line<'static>> {
        let mut out: Vec<Line<'static>> = vec![Line::from(Span::styled(
            self.title.clone(),
            Style::new().bold().cyan(),
        ))];
        out.extend(self.lines.iter().map(|l| Line::from(l.text.clone())));
        out.push(match self.ok {
            None => Line::from(Span::styled(
                "… running (esc leaves it running in the background)",
                Style::new().fg(Color::DarkGray),
            )),
            Some(true) => Line::from(Span::styled("✓ done", Style::new().fg(Color::Green).bold())),
            Some(false) => Line::from(Span::styled("✗ failed", Style::new().fg(Color::Red).bold())),
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::ui::app::{App, Screen};
    use std::time::Instant;

    fn timed_render(lines: usize) -> std::time::Duration {
        let mut a = App::new(&Config::default());
        a.outputs.push(OutputPanel::new("compose build x".into()));
        for i in 0..lines {
            a.outputs[0].push(format!(
                "#{i} [stage 3/7] RUN cargo build --release --locked ................"
            ));
        }
        a.push(Screen::Output(0));
        a.text.follow = true;
        let t = Instant::now();
        for _ in 0..20 {
            crate::ui::testing::render_to_string(&mut a, 120, 40);
        }
        let t = t.elapsed();
        let screen = crate::ui::testing::render_to_string(&mut a, 120, 40);
        if lines > 0 {
            assert!(
                screen.contains(&format!("#{} [stage", lines - 1)),
                "follows the bottom:\n{screen}"
            );
        }
        t
    }

    #[test]
    fn follows_the_bottom_of_long_output() {
        timed_render(10_000);
    }
}
