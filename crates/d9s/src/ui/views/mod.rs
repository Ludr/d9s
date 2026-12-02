pub mod compose;
pub mod container_detail;
pub mod containers;
pub mod dialog;
pub mod help;
pub mod images;
pub mod logs;
pub mod networks;
pub mod output;
pub mod text;
pub mod volumes;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::ui::app::{
    App, DetailKey, DetailResult, Dialog, DialogAction, Effect, LogTarget, Screen, ViewKind,
    detail_key,
};
use crate::ui::table::ListSpec;

/// The rows and columns of a list view (unfiltered).
pub fn list_spec(_app: &App, kind: &ViewKind) -> ListSpec {
    let (headers, widths): (Vec<&'static str>, Vec<Constraint>) = match kind {
        ViewKind::Containers { project } => return containers::spec(_app, project.as_ref()),
        ViewKind::Compose => return compose::spec(_app),
        ViewKind::Images => return images::spec(_app),
        ViewKind::Volumes => return volumes::spec(_app),
        ViewKind::Networks => return networks::spec(_app),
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
        Screen::List(ViewKind::Compose) => compose::on_key(app, k),
        Screen::List(ViewKind::Images) => images::on_key(app, k),
        Screen::List(ViewKind::Volumes) => volumes::on_key(app, k),
        Screen::List(ViewKind::Networks) => networks::on_key(app, k),
        Screen::ContainerDetail { id, raw } => match k.code {
            KeyCode::Char('y') => {
                if let Some(Screen::ContainerDetail { raw: r, .. }) = app.nav.last_mut() {
                    *r = !raw;
                }
                app.text = Default::default();
                Some(Effect::None)
            }
            KeyCode::Char('l') => {
                app.push(Screen::Logs(LogTarget::Container(id)));
                Some(Effect::None)
            }
            _ => None,
        },
        Screen::Logs(_) => logs::on_key(app, k),
        Screen::Detail { .. } if k.code == KeyCode::Char('y') => {
            app.raw_detail = !app.raw_detail;
            app.text = Default::default();
            Some(Effect::None)
        }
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
pub fn render_screen(app: &mut App, f: &mut Frame, area: Rect, s: &Screen) {
    if let Screen::Logs(_) = s {
        return logs::render(app, f, area);
    }
    match text_lines(app, s) {
        Some(lines) => {
            let mut st = std::mem::take(&mut app.text);
            text::render_text(f, area, lines, &mut st);
            app.text = st;
        }
        None => f.render_widget(ratatui::widgets::Paragraph::new("…"), area),
    }
}

/// The content of a text screen, or `None` for screens that are not text.
pub fn text_lines(app: &App, s: &Screen) -> Option<Vec<Line<'static>>> {
    if let Screen::Logs(_) = s {
        return app.logs.as_ref().map(logs::all_lines);
    }
    if let Screen::Output(i) = s {
        return app.outputs.get(*i).map(|o| o.text_lines());
    }
    let raw = matches!(s, Screen::ContainerDetail { raw: true, .. }) || app.raw_detail;
    let key = detail_key(s)?;
    let what = match key {
        DetailKey::Container(_) => "container",
        DetailKey::Image(_) => "image",
        DetailKey::Volume(_) => "volume",
        DetailKey::Network(_) => "network",
    };
    let dim = |t: String| {
        vec![Line::from(Span::styled(
            t,
            Style::new().fg(Color::DarkGray),
        ))]
    };
    Some(match app.details.get(&key) {
        None | Some(DetailResult::Loading) => dim("loading…".into()),
        Some(DetailResult::Gone) => vec![Line::from(Span::styled(
            format!("{what} no longer exists"),
            Style::new().fg(Color::Red).bold(),
        ))],
        Some(DetailResult::Failed(e)) => vec![Line::from(Span::styled(
            e.clone(),
            Style::new().fg(Color::Red),
        ))],
        Some(DetailResult::Loaded { raw: json, .. }) if raw => text::json_lines(json),
        Some(DetailResult::Loaded { summary, .. }) => text::summary_lines(summary),
    })
}

/// Turn a confirmed dialog into an effect.
pub fn dialog_effect(app: &mut App, d: Dialog) -> Option<Effect> {
    let force = d.checked(0);
    let (volumes, rmi) = (d.checked(0), d.checked(1));
    match d.on_confirm {
        DialogAction::ComposeDown(p) => {
            let opts = d9s_compose::DownOptions {
                volumes,
                remove_orphans: true,
                rmi: if rmi {
                    d9s_compose::Rmi::Local
                } else {
                    d9s_compose::Rmi::None
                },
                timeout: None,
            };
            app.run_compose(crate::docker::actions::ComposeOp::Down(opts), *p);
            None
        }
        DialogAction::RemoveImage { reference } => Some(Effect::Dispatch(
            crate::docker::actions::Action::RemoveImage { reference, force },
        )),
        DialogAction::RemoveVolume { name } => Some(Effect::Dispatch(
            crate::docker::actions::Action::RemoveVolume { name, force },
        )),
        DialogAction::ForgetProject(key) => {
            app.forget_project(&key);
            None
        }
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
