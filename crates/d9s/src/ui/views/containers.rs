use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Constraint;
use ratatui::style::{Color, Style};

use crate::docker::actions::Action;
use crate::store::compose::{L_PROJECT, ProjectKey};
use crate::ui::app::{App, Dialog, DialogAction, Effect, LogTarget, Mode, Screen};
use crate::ui::table::{ListRow, ListSpec};

pub fn spec(app: &App, project: Option<&ProjectKey>) -> ListSpec {
    let rows = app
        .store
        .containers
        .values()
        .filter(|c| project.is_none_or(|p| c.labels.get(L_PROJECT) == Some(&p.name)))
        .map(|c| {
            let stats = app.store.stats.get(&c.id);
            let style = match c.state.as_str() {
                "running" if c.health.as_deref() == Some("unhealthy") => {
                    Style::new().fg(Color::Red)
                }
                "running" => Style::new().fg(Color::Green),
                "paused" | "restarting" => Style::new().fg(Color::Yellow),
                "dead" => Style::new().fg(Color::Red),
                _ => Style::new().fg(Color::DarkGray),
            };
            ListRow {
                id: c.id.clone(),
                cells: vec![
                    c.name.clone(),
                    c.labels.get(L_PROJECT).cloned().unwrap_or_default(),
                    c.image.clone(),
                    short_status(&c.status),
                    c.ports.join(", "),
                    stats
                        .map(|s| format!("{:.1}", s.cpu_percent))
                        .unwrap_or_else(|| "-".into()),
                    stats
                        .map(|s| human_bytes(s.mem_bytes))
                        .unwrap_or_else(|| "-".into()),
                    humanize_age(app.now - c.created),
                ],
                style,
            }
        })
        .collect();
    ListSpec {
        headers: vec![
            "NAME", "PROJECT", "IMAGE", "STATUS", "PORTS", "CPU%", "MEM", "AGE",
        ],
        widths: vec![
            Constraint::Fill(3),
            Constraint::Fill(1),
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Fill(2),
            Constraint::Length(6),
            Constraint::Length(9),
            Constraint::Length(5),
        ],
        rows,
    }
}

pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    let id = app.selected_id()?;
    let c = app.store.containers.get(&id)?.clone();
    let running = c.state == "running";
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    Some(match k.code {
        KeyCode::Char('d') if ctrl => {
            let mut d = Dialog::confirm(
                "Delete container",
                vec![format!("Delete container {}?", c.name)],
                DialogAction::RemoveContainer { id },
            );
            if running {
                d = d.with_checkbox("force (the container is running)");
            }
            app.mode = Mode::Dialog(d);
            Effect::None
        }
        _ if ctrl => return None,
        KeyCode::Enter => {
            app.push(Screen::ContainerDetail { id, raw: false });
            Effect::None
        }
        KeyCode::Char('l') => {
            app.push(Screen::Logs(LogTarget::Container(id)));
            Effect::None
        }
        KeyCode::Char('s') if !running => {
            app.set_status(format!("{} is not running", c.name), true);
            Effect::None
        }
        KeyCode::Char('s') => Effect::OpenShell(id),
        KeyCode::Char('r') => Effect::Dispatch(Action::Restart(id)),
        KeyCode::Char('x') => Effect::Dispatch(Action::StartStop(id)),
        KeyCode::Char('p') => Effect::Dispatch(Action::PauseToggle(id)),
        _ => return None,
    })
}

/// Docker's status text without its relative time ("Up 2 hours (healthy)" → "Up (healthy)"),
/// which would go stale between refreshes; the AGE column carries the time.
pub fn short_status(status: &str) -> String {
    let word = status.split_whitespace().next().unwrap_or("");
    let code = status
        .strip_prefix(word)
        .map(str::trim_start)
        .filter(|r| r.starts_with('(') && word != "Up")
        .and_then(|r| r.find(')').map(|i| &r[..=i]));
    let suffix = status
        .rfind(" (")
        .filter(|_| word == "Up")
        .map(|i| &status[i..])
        .unwrap_or("");
    match code {
        Some(c) => format!("{word} {c}"),
        None => format!("{word}{suffix}"),
    }
}

pub fn humanize_age(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

pub fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if b < 1024 {
        return format!("{b}B");
    }
    let mut v = b as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1}{}", UNITS[i])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::docker::actions::Action;
    use crate::store::{ContainerRow, StatsSample, StoreUpdate};
    use crate::ui::app::ViewKind;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::collections::BTreeMap;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }
    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    pub fn row(id: &str, name: &str, state: &str, status: &str) -> ContainerRow {
        ContainerRow {
            id: id.into(),
            name: name.into(),
            image: "nginx:1.27".into(),
            state: state.into(),
            status: status.into(),
            created: 0,
            ..Default::default()
        }
    }

    fn app_with(rows: Vec<ContainerRow>) -> App {
        let mut a = App::new(&Config::default());
        a.now = 3600 * 3;
        a.on_update(StoreUpdate::ReplaceContainers(rows));
        a
    }

    #[test]
    fn tall_terminal_gets_big_header_with_logo_info_and_hints() {
        let mut a = app_with(vec![
            row("1", "api", "running", "Up"),
            row("2", "web", "running", "Up"),
        ]);
        a.engine.context = Some("colima".into());
        a.engine.version = Some("29.5.2".into());
        let t = crate::ui::testing::render_to_string(&mut a, 140, 30);
        let lines: Vec<&str> = t.lines().collect();
        assert!(
            lines[0..6]
                .iter()
                .any(|l| l.contains("Context:") && l.contains("colima")),
            "{t}"
        );
        assert!(
            lines[0..6]
                .iter()
                .any(|l| l.contains("Docker:") && l.contains("29.5.2")),
            "{t}"
        );
        assert!(
            lines[0..6]
                .iter()
                .any(|l| l.contains("<l>") && l.contains("logs")),
            "hints in header:\n{t}"
        );
        assert!(
            lines[0..6].iter().any(|l| l.contains("|____/")),
            "logo:\n{t}"
        );
        // the view is framed, with its title and count in the top border
        let top = lines.iter().find(|l| l.contains("containers")).unwrap();
        assert!(top.contains('┌') && top.contains("[2]"), "{top}");
        assert!(lines.iter().any(|l| l.contains('└')), "{t}");
        // breadcrumbs at the bottom
        assert!(lines.last().unwrap().contains("<containers>"), "{t}");
    }

    #[test]
    fn long_engine_host_is_cut_before_the_hints() {
        let mut a = app_with(vec![row("1", "api", "running", "Up")]);
        a.engine.host = "unix:///very/long/path/to/some/engine/that/never/ends/docker.sock".into();
        let t = crate::ui::testing::render_to_string(&mut a, 140, 30);
        let engine = t.lines().find(|l| l.contains("Engine:")).unwrap();
        assert!(
            engine.contains("…  "),
            "cut with a gap before the hints: {engine:?}"
        );
        assert!(engine.contains("<l>"), "{engine:?}");
    }

    #[test]
    fn short_terminal_keeps_a_one_line_header_and_footer_hints() {
        let mut a = app_with(vec![row("1", "api", "running", "Up")]);
        let t = crate::ui::testing::render_to_string(&mut a, 140, 12);
        assert!(!t.contains("|____/"), "no logo when short:\n{t}");
        assert!(t.lines().next().unwrap().contains("d9s"), "{t}");
        assert!(t.contains('┌') && t.contains("api"), "{t}");
        assert!(
            t.lines().last().unwrap().contains("<l>"),
            "hints in footer:\n{t}"
        );
    }

    #[test]
    fn narrow_terminal_drops_the_logo_before_the_hints() {
        let mut a = app_with(vec![row("1", "api", "running", "Up")]);
        let t = crate::ui::testing::render_to_string(&mut a, 70, 30);
        assert!(!t.contains("|____/"), "{t}");
        assert!(t.contains("Context:"), "{t}");
    }

    #[test]
    fn selection_stays_on_the_same_container_when_rows_shift() {
        let mut a = app_with(vec![
            row("1", "api", "running", "Up"),
            row("3", "web", "running", "Up"),
        ]);
        crate::ui::testing::render_to_string(&mut a, 120, 10);
        a.handle_key(key('j'));
        assert_eq!(a.selected_id().as_deref(), Some("3"));
        crate::ui::testing::render_to_string(&mut a, 120, 10);
        // a new container sorts in above the cursor
        a.on_update(StoreUpdate::UpsertContainer(row(
            "2", "db", "running", "Up",
        )));
        crate::ui::testing::render_to_string(&mut a, 120, 10);
        assert_eq!(a.selected_id().as_deref(), Some("3"));
        assert_eq!(
            a.handle_key(key('r')),
            Effect::Dispatch(Action::Restart("3".into()))
        );
        // the selected container goes away: the cursor keeps its position
        a.on_update(StoreUpdate::RemoveContainer("3".into()));
        crate::ui::testing::render_to_string(&mut a, 120, 10);
        assert_eq!(a.selected_id().as_deref(), Some("2"));
    }

    #[test]
    fn x_on_running_dispatches_startstop() {
        let mut a = app_with(vec![row("1", "web", "running", "Up 2 hours")]);
        assert_eq!(
            a.handle_key(key('x')),
            Effect::Dispatch(Action::StartStop("1".into()))
        );
        assert_eq!(
            a.handle_key(key('r')),
            Effect::Dispatch(Action::Restart("1".into()))
        );
        assert_eq!(
            a.handle_key(key('p')),
            Effect::Dispatch(Action::PauseToggle("1".into()))
        );
    }

    #[test]
    fn enter_and_l_open_screens() {
        let mut a = app_with(vec![row("1", "web", "running", "Up")]);
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(
            a.screen(),
            &Screen::ContainerDetail {
                id: "1".into(),
                raw: false
            }
        );
        a.handle_key(key('q'));
        a.handle_key(key('l'));
        assert_eq!(
            a.screen(),
            &Screen::Logs(crate::ui::app::LogTarget::Container("1".into()))
        );
    }

    #[test]
    fn s_opens_shell_only_when_running() {
        let mut a = app_with(vec![
            row("1", "a-web", "running", "Up"),
            row("2", "b-old", "exited", "Exited (0)"),
        ]);
        assert_eq!(a.handle_key(key('s')), Effect::OpenShell("1".into()));
        a.handle_key(key('j'));
        assert_eq!(a.handle_key(key('s')), Effect::None);
        assert!(a.status.as_ref().unwrap().text.contains("is not running"));
    }

    #[test]
    fn render_reports_visible_running_ids() {
        let rows: Vec<_> = (0..40)
            .map(|i| {
                row(
                    &format!("id{i:02}"),
                    &format!("c{i:02}"),
                    if i % 2 == 0 { "running" } else { "exited" },
                    "Up",
                )
            })
            .collect();
        let mut a = app_with(rows);
        // 20 lines: 1 header + 2 frame borders + 1 footer + 1 table header → 15 visible rows (c00..c14)
        crate::ui::testing::render_to_string(&mut a, 120, 20);
        let want: Vec<String> = (0..15).step_by(2).map(|i| format!("id{i:02}")).collect();
        assert_eq!(a.visible_running, want);
        // select the last row: the window scrolls to c25..c39
        a.handle_key(key('G'));
        crate::ui::testing::render_to_string(&mut a, 120, 20);
        let want: Vec<String> = (26..40).step_by(2).map(|i| format!("id{i:02}")).collect();
        assert_eq!(a.visible_running, want);
        a.goto(ViewKind::Images);
        crate::ui::testing::render_to_string(&mut a, 120, 20);
        assert!(a.visible_running.is_empty(), "other views stop stats");
    }

    #[test]
    fn keys_on_empty_list_do_nothing() {
        let mut a = app_with(vec![]);
        assert_eq!(a.handle_key(key('r')), Effect::None);
        assert_eq!(a.handle_key(code(KeyCode::Enter)), Effect::None);
    }

    #[test]
    fn ctrl_d_opens_dialog_defaulting_no() {
        let mut a = app_with(vec![row("1", "web", "exited", "Exited (0)")]);
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(
            matches!(&a.mode, Mode::Dialog(Dialog { checkboxes, .. }) if checkboxes.is_empty())
        );
        assert_eq!(a.handle_key(code(KeyCode::Enter)), Effect::None);
        assert!(matches!(a.mode, Mode::Normal));
    }

    #[test]
    fn delete_dialog_names_the_container_only_in_the_question() {
        let id = format!("{:064x}", 7);
        let mut a = app_with(vec![row(&id, "web", "exited", "Exited (0)")]);
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let Mode::Dialog(d) = &a.mode else {
            panic!("no dialog")
        };
        assert_eq!(d.title, "Delete container");
        assert_eq!(d.body, vec!["Delete container web?".to_string()]);
    }

    #[test]
    fn dialog_yes_dispatches_remove_with_force_when_checked() {
        let mut a = app_with(vec![row("1", "web", "running", "Up")]);
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(
            matches!(&a.mode, Mode::Dialog(Dialog { checkboxes, .. }) if checkboxes.len() == 1)
        );
        a.handle_key(code(KeyCode::Up)); // from Cancel to "force"
        a.handle_key(key(' ')); // check it
        a.handle_key(code(KeyCode::Down)); // back to the buttons
        a.handle_key(code(KeyCode::Right)); // OK
        assert_eq!(
            a.handle_key(code(KeyCode::Enter)),
            Effect::Dispatch(Action::RemoveContainer {
                id: "1".into(),
                force: true
            })
        );
    }

    #[test]
    fn project_view_filters_rows() {
        let mut shop = row("1", "shop-web-1", "running", "Up");
        shop.labels =
            BTreeMap::from([("com.docker.compose.project".to_string(), "shop".to_string())]);
        let a = app_with(vec![shop, row("2", "other", "running", "Up")]);
        let key = crate::store::compose::ProjectKey {
            endpoint: a.engine.host.clone(),
            name: "shop".into(),
        };
        let rows = a.visible_rows(&ViewKind::Containers { project: Some(key) });
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "1");
    }

    #[test]
    fn age_humanize() {
        assert_eq!(humanize_age(45), "45s");
        assert_eq!(humanize_age(12 * 60), "12m");
        assert_eq!(humanize_age(3600), "1h");
        assert_eq!(humanize_age(5 * 86400 + 10), "5d");
        assert_eq!(humanize_age(-5), "0s");
    }

    #[test]
    fn status_drops_relative_time() {
        assert_eq!(short_status("Up 2 hours (healthy)"), "Up (healthy)");
        assert_eq!(short_status("Up Less than a second"), "Up");
        assert_eq!(short_status("Up 3 minutes (Paused)"), "Up (Paused)");
        assert_eq!(short_status("Exited (1) 5 minutes ago"), "Exited (1)");
        assert_eq!(short_status("Created"), "Created");
        assert_eq!(
            short_status("Restarting (1) 2 seconds ago"),
            "Restarting (1)"
        );
    }

    #[test]
    fn bytes_humanize() {
        assert_eq!(human_bytes(512), "512B");
        assert_eq!(human_bytes(1_500_000), "1.4MiB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0GiB");
    }

    #[test]
    fn containers_view_snapshot() {
        let mut healthy = row("1", "shop-web-1", "running", "Up 2 hours (healthy)");
        healthy.ports = vec!["0.0.0.0:8080->80/tcp".into()];
        healthy.labels =
            BTreeMap::from([("com.docker.compose.project".to_string(), "shop".to_string())]);
        healthy.created = 3600;
        let exited = row("2", "migrate", "exited", "Exited (1) 5 minutes ago");
        let mut cjk = row(
            "3",
            "コンテナ🐳とても長い名前のコンテナです",
            "running",
            "Up 3 hours",
        );
        cjk.image =
            "registry.example.com/very/long/path/to/an/image/that/does/not/fit:2026-12-02".into();
        let mut a = app_with(vec![healthy, exited, cjk]);
        a.on_update(StoreUpdate::Stats(
            "1".into(),
            StatsSample {
                cpu_percent: 12.34,
                mem_bytes: 50 * 1024 * 1024,
                mem_limit: 0,
            },
        ));
        insta::assert_snapshot!(crate::ui::testing::render_to_string(&mut a, 120, 8));
    }
}
