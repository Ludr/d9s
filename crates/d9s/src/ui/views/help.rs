use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::ui::app::Screen;
use crate::ui::keys::{GLOBAL, hints};

pub fn render(f: &mut Frame, area: Rect, for_screen: Option<&Screen>) {
    let mut lines = vec![Line::from(Span::styled(
        "This view",
        Style::new().bold().cyan(),
    ))];
    for (k, d) in for_screen.map(hints).unwrap_or_default() {
        lines.push(Line::from(vec![
            Span::styled(format!("  {k:<10}"), Style::new().yellow()),
            Span::raw(d),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "Everywhere",
        Style::new().bold().cyan(),
    )));
    for (k, d) in GLOBAL {
        lines.push(Line::from(vec![
            Span::styled(format!("  {k:<10}"), Style::new().yellow()),
            Span::raw(*d),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "Views",
        Style::new().bold().cyan(),
    )));
    for v in [
        ":containers (:c)",
        ":compose (:project)",
        ":images (:i)",
        ":volumes (:v)",
        ":networks (:n)",
        ":ctx",
        ":prune",
    ] {
        lines.push(Line::from(format!("  {v}")));
    }
    f.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" Help ")),
        area,
    );
}
