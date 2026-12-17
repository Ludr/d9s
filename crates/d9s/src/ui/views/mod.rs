pub mod compose;
pub mod container_detail;
pub mod containers;
pub mod contexts;
pub mod dialog;
pub mod events;
pub mod help;
pub mod images;
pub mod logs;
pub mod networks;
pub mod output;
pub mod prune;
pub mod text;
pub mod volumes;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::ui::app::{
    App, DetailKey, DetailResult, Dialog, DialogAction, Effect, LogTarget, Screen, ViewKind,
    detail_key,
};
use crate::ui::table::ListSpec;

/// The rows and columns of a list view (unfiltered).
pub fn list_spec(app: &App, kind: &ViewKind) -> ListSpec {
    match kind {
        ViewKind::Containers { project } => containers::spec(app, project.as_ref()),
        ViewKind::Compose => compose::spec(app),
        ViewKind::Images => images::spec(app),
        ViewKind::Volumes => volumes::spec(app),
        ViewKind::Networks => networks::spec(app),
        ViewKind::Contexts => contexts::spec(app),
    }
}

/// View-specific keys (after global keys and list navigation).
pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    match app.screen().clone() {
        Screen::List(ViewKind::Containers { .. }) => containers::on_key(app, k),
        Screen::List(ViewKind::Compose) => compose::on_key(app, k),
        Screen::List(ViewKind::Images) => images::on_key(app, k),
        Screen::List(ViewKind::Contexts) => contexts::on_key(app, k),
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

/// Hook after a list renders, with the rows that are on screen.
pub fn after_list_render(app: &mut App, v: &ViewKind, shown: &[crate::ui::table::ListRow]) {
    app.visible_running = match v {
        ViewKind::Containers { .. } => shown
            .iter()
            .filter(|r| {
                app.store
                    .containers
                    .get(&r.id)
                    .is_some_and(|c| c.state == "running")
            })
            .map(|r| r.id.clone())
            .collect(),
        _ => Vec::new(),
    };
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
    // The container's events go under its summary (and stay once it is gone), as in k9s.
    let events = match (&key, &app.events) {
        (DetailKey::Container(id), Some(ev)) if !raw && ev.id == *id => {
            let mut l = vec![Line::default()];
            l.extend(events::event_lines(&ev.log, crate::ui::app::unix_now()));
            l
        }
        _ => Vec::new(),
    };
    Some(match app.details.get(&key) {
        None | Some(DetailResult::Loading) => dim("loading…".into()),
        Some(DetailResult::Gone) => {
            let mut l = vec![Line::from(Span::styled(
                format!("{what} no longer exists"),
                Style::new().fg(Color::Red).bold(),
            ))];
            l.extend(events);
            l
        }
        Some(DetailResult::Failed(e)) => vec![Line::from(Span::styled(
            e.clone(),
            Style::new().fg(Color::Red),
        ))],
        Some(DetailResult::Loaded { raw: json, .. }) if raw => text::json_lines(json),
        Some(DetailResult::Loaded { summary, .. }) => {
            let mut l = text::summary_lines(summary);
            l.extend(events.into_iter().skip(1));
            l
        }
    })
}

/// What d9s passes to `docker compose down`. `--remove-orphans` always: d9s finds a project
/// by its label, so containers of services since removed from the file belong to it too.
pub fn down_options(volumes: bool, rmi_local: bool) -> d9s_compose::DownOptions {
    d9s_compose::DownOptions {
        volumes,
        remove_orphans: true,
        rmi: if rmi_local {
            d9s_compose::Rmi::Local
        } else {
            d9s_compose::Rmi::None
        },
        timeout: None,
    }
}

/// Turn a confirmed dialog into an effect.
pub fn dialog_effect(app: &mut App, d: Dialog) -> Option<Effect> {
    let force = d.checked(0);
    let (volumes, rmi) = (d.checked(0), d.checked(1));
    if let DialogAction::Prune(_) = &d.on_confirm {
        return Some(Effect::Dispatch(prune::confirm(&d)));
    }
    match d.on_confirm {
        DialogAction::ComposeDown(p) => {
            let opts = down_options(volumes, rmi);
            app.run_compose(crate::docker::actions::ComposeOp::Down(opts), *p);
            None
        }
        DialogAction::RemoveImage { reference } => Some(Effect::Dispatch(
            crate::docker::actions::Action::RemoveImage { reference, force },
        )),
        DialogAction::RemoveVolume { name } => Some(Effect::Dispatch(
            crate::docker::actions::Action::RemoveVolume { name, force },
        )),
        DialogAction::Prune(_) => unreachable!("handled above"),
        DialogAction::Quit => Some(Effect::Quit),
        DialogAction::Bulk(plan) => {
            app.start_bulk(*plan, volumes, rmi);
            None
        }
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
    app.set_status("measuring disk usage…", false);
    app.requests.push(crate::ui::app::Request::LoadDiskUsage);
    Effect::None
}
