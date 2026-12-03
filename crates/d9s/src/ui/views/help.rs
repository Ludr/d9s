use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::ui::app::{Screen, ViewKind};
use crate::ui::keys::{GLOBAL, hints};

/// Keys of the Compose view that run the `docker compose` CLI.
pub const COMPOSE_CLI_KEYS: [&str; 6] = ["u", "R", "d", "D", "p", "b"];

/// `compose_unavailable`: why Compose CLI keys don't work, if they don't.
pub fn render(
    f: &mut Frame,
    area: Rect,
    for_screen: Option<&Screen>,
    compose_unavailable: Option<&str>,
    bulk_mode: bool,
) {
    let compose_view = matches!(for_screen, Some(Screen::List(ViewKind::Compose)));
    let mut lines = vec![Line::from(Span::styled(
        "This view",
        Style::new().bold().cyan(),
    ))];
    for (k, d) in for_screen.map(|s| hints(s, bulk_mode)).unwrap_or_default() {
        let desc = match compose_unavailable {
            Some(why) if compose_view && COMPOSE_CLI_KEYS.contains(&k) => Span::styled(
                format!("{d} (unavailable: {why})"),
                Style::new().dark_gray(),
            ),
            _ => Span::raw(d),
        };
        lines.push(Line::from(vec![
            Span::styled(format!("  {k:<10}"), Style::new().yellow()),
            desc,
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
