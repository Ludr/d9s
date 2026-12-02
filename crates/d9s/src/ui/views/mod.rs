pub mod containers;
pub mod dialog;
pub mod help;

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};

use crate::ui::app::{App, Dialog, DialogAction, Effect, Screen, ViewKind};
use crate::ui::table::ListSpec;

/// The rows and columns of a list view (unfiltered).
pub fn list_spec(_app: &App, kind: &ViewKind) -> ListSpec {
    let (headers, widths): (Vec<&'static str>, Vec<Constraint>) = match kind {
        ViewKind::Containers { project } => return containers::spec(_app, project.as_ref()),
        ViewKind::Compose => (vec!["NAME"], vec![Constraint::Fill(1)]),
        ViewKind::Images => (vec!["REPOSITORY"], vec![Constraint::Fill(1)]),
        ViewKind::Volumes => (vec!["NAME"], vec![Constraint::Fill(1)]),
        ViewKind::Networks => (vec!["NAME"], vec![Constraint::Fill(1)]),
        ViewKind::Contexts => (vec!["NAME"], vec![Constraint::Fill(1)]),
    };
    ListSpec {
        headers,
        widths,
        rows: vec![],
    }
}

/// View-specific keys (after global keys and list navigation).
pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    match app.screen().clone() {
        Screen::List(ViewKind::Containers { .. }) => containers::on_key(app, k),
        _ => None,
    }
}

/// Called before esc/q pops a screen (e.g. to cancel log streams). `Some` overrides the pop.
pub fn on_back(_app: &mut App) -> Option<Effect> {
    None
}

/// Hook after a list renders (e.g. report visible rows for stats).
pub fn after_list_render(
    _app: &mut App,
    _v: &ViewKind,
    _spec: &ListSpec,
    _selected: usize,
    _area: Rect,
) {
}

/// Non-list screens.
pub fn render_screen(_app: &mut App, f: &mut Frame, area: Rect, _s: &Screen) {
    f.render_widget(ratatui::widgets::Paragraph::new("…"), area);
}

/// Turn a confirmed dialog into an effect.
pub fn dialog_effect(_app: &mut App, d: Dialog) -> Option<Effect> {
    let force = d.checked(0);
    match d.on_confirm {
        DialogAction::None => None,
        DialogAction::Dispatch(a) => Some(Effect::Dispatch(a)),
        DialogAction::RemoveContainer { id } => Some(Effect::Dispatch(
            crate::docker::actions::Action::RemoveContainer { force, id },
        )),
    }
}

/// `:prune` (implemented with the prune dialog).
pub fn open_prune(app: &mut App) -> Effect {
    app.set_status("prune is not available yet", true);
    Effect::None
}
