//! The Compose view: projects derived from labels plus remembered ones.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Constraint;
use ratatui::style::{Color, Style};

use crate::docker::actions::{Action, ComposeOp};
use crate::store::compose::{Project, ProjectStatus};
use crate::ui::app::{
    App, ComposeAvail, Dialog, DialogAction, Effect, LogTarget, Mode, Screen, ViewKind,
};
use crate::ui::table::{ListRow, ListSpec};

pub fn status_text(s: &ProjectStatus) -> String {
    match s {
        ProjectStatus::Running { running, total } => format!("running {running}/{total}"),
        ProjectStatus::Down => "down".into(),
        ProjectStatus::ComposeFileMissing => "compose file missing".into(),
    }
}

/// Config files, shown relative to the working directory when inside it.
fn files_text(p: &Project) -> String {
    p.config_files
        .iter()
        .map(|f| {
            f.strip_prefix(&p.working_dir)
                .unwrap_or(f)
                .display()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn spec(app: &App) -> ListSpec {
    let rows = app
        .projects()
        .into_iter()
        .map(|p| {
            let bulk = crate::ui::bulk::shown(app).and_then(|b| {
                b.state_of(&p.key.name)
                    .and_then(|s| crate::ui::bulk::cell_text(s, b.verb, &status_text(&p.status)))
            });
            let style = match p.status {
                ProjectStatus::Running { running, total } if running == total => {
                    Style::new().fg(Color::Green)
                }
                ProjectStatus::Running { .. } => Style::new().fg(Color::Yellow),
                ProjectStatus::Down => Style::new().fg(Color::DarkGray),
                ProjectStatus::ComposeFileMissing => Style::new().fg(Color::Red),
            };
            let (status, style) = match bulk {
                Some((text, style)) => (text, style),
                None => (status_text(&p.status), style),
            };
            ListRow {
                id: p.key.name.clone(),
                cells: vec![
                    p.key.name.clone(),
                    status,
                    p.services.iter().cloned().collect::<Vec<_>>().join(", "),
                    files_text(&p),
                    p.working_dir.display().to_string(),
                ],
                style,
            }
        })
        .collect();
    ListSpec {
        headers: vec!["NAME", "STATUS", "SERVICES", "CONFIG FILES", "WORKING DIR"],
        widths: vec![
            Constraint::Fill(2),
            Constraint::Length(21),
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Fill(3),
        ],
        rows,
    }
}

/// `Err(status message)` if the Compose CLI can't run.
pub fn compose_ready(app: &App) -> Result<(), String> {
    match &app.compose {
        ComposeAvail::Ready => Ok(()),
        ComposeAvail::Detecting => Err("still looking for docker compose…".into()),
        ComposeAvail::Unavailable(e) => Err(e.clone()),
    }
}

fn first_file(p: &Project) -> String {
    p.config_files
        .first()
        .map(|f| f.display().to_string())
        .unwrap_or_else(|| p.working_dir.display().to_string())
}

/// Start all of `p` if any container isn't running, else stop all.
pub fn start_or_stop(app: &App, p: &Project) -> Action {
    let any_stopped = p.container_ids.iter().any(|id| {
        app.store
            .containers
            .get(id)
            .is_none_or(|c| c.state != "running")
    });
    let (name, ids) = (p.key.name.clone(), p.container_ids.clone());
    if any_stopped {
        Action::ProjectStart { name, ids }
    } else {
        Action::ProjectStop { name, ids }
    }
}

pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    if app.bulk_mode
        && let Some(e) = crate::ui::bulk::on_key(app, k)
    {
        return Some(e);
    }
    let name = app.selected_id()?;
    let p = app.project(&name)?;
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let cli = |app: &mut App, op: ComposeOp| {
        match compose_ready(app) {
            Err(e) => app.set_status(e, true),
            Ok(()) if p.status == ProjectStatus::ComposeFileMissing => {
                app.set_status(format!("compose file missing: {}", first_file(&p)), true)
            }
            Ok(()) => app.run_compose(op, p.clone()),
        }
        Some(Effect::None)
    };
    match k.code {
        KeyCode::Char('d') if ctrl => {
            if p.status == ProjectStatus::Down || p.status == ProjectStatus::ComposeFileMissing {
                app.mode = Mode::Dialog(Dialog::confirm(
                    "Forget project",
                    vec![
                        format!("Forget {}?", p.key.name),
                        "It is removed from this list until its containers exist again.".into(),
                        "Nothing is deleted.".into(),
                    ],
                    DialogAction::ForgetProject(p.key.clone()),
                ));
            } else {
                app.set_status(
                    "only down projects can be forgotten (use d or D to bring it down)",
                    true,
                );
            }
            Some(Effect::None)
        }
        _ if ctrl => None,
        KeyCode::Enter => {
            app.push(Screen::List(ViewKind::Containers {
                project: Some(p.key),
            }));
            Some(Effect::None)
        }
        KeyCode::Char('o') => {
            match app.last_output.get(&p.key) {
                Some(&i) => app.push(Screen::Output(i)),
                None => app.set_status(format!("no output for {} yet", p.key.name), true),
            }
            Some(Effect::None)
        }
        KeyCode::Char('l') => {
            if p.container_ids.is_empty() {
                app.set_status(format!("{} has no containers", p.key.name), true);
            } else {
                app.push(Screen::Logs(LogTarget::Project(p.key)));
            }
            Some(Effect::None)
        }
        KeyCode::Char('r') | KeyCode::Char('x') if p.container_ids.is_empty() => {
            app.set_status(
                format!("{} has no containers (use u to bring it up)", p.key.name),
                true,
            );
            Some(Effect::None)
        }
        KeyCode::Char('r') => Some(Effect::Dispatch(Action::ProjectRestart {
            name: p.key.name,
            ids: p.container_ids,
        })),
        KeyCode::Char('x') => Some(Effect::Dispatch(start_or_stop(app, &p))),
        KeyCode::Char('u') => cli(app, ComposeOp::Up),
        KeyCode::Char('R') => cli(app, ComposeOp::Recreate),
        KeyCode::Char('p') => cli(app, ComposeOp::Pull),
        KeyCode::Char('b') => cli(app, ComposeOp::Build),
        // no ComposeFileMissing check for down: `docker compose -p NAME down` needs no file
        KeyCode::Char('D') => {
            match compose_ready(app) {
                Err(e) => app.set_status(e, true),
                Ok(()) => app.run_compose(ComposeOp::Down(super::down_options(false, false)), p),
            }
            Some(Effect::None)
        }
        KeyCode::Char('d') => {
            if let Err(e) = compose_ready(app) {
                app.set_status(e, true);
            } else {
                app.mode = Mode::Dialog(
                    Dialog::confirm(
                        "Compose down",
                        vec![format!(
                            "Stop and remove the containers and networks of {}?",
                            p.key.name
                        )],
                        DialogAction::ComposeDown(Box::new(p)),
                    )
                    .with_checkbox("remove volumes (-v)")
                    .with_checkbox("remove images (--rmi local)"),
                );
            }
            Some(Effect::None)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Config;
    use crate::docker::actions::{Action, ComposeOp};
    use crate::store::compose::{
        L_FILES, L_PROJECT, L_SERVICE, L_WORKDIR, Project, ProjectKey, ProjectStatus,
    };
    use crate::store::{ContainerRow, StoreUpdate};
    use crate::ui::app::{App, ComposeAvail, Effect, Mode, Request, Screen, ViewKind};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use d9s_compose::{DownOptions, Rmi};
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    const EP: &str = "unix:///test.sock";

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }
    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn svc(id: &str, project: &str, service: &str, state: &str) -> ContainerRow {
        ContainerRow {
            id: id.into(),
            name: format!("{project}-{service}-1"),
            state: state.into(),
            labels: BTreeMap::from([
                (L_PROJECT.to_string(), project.to_string()),
                (L_SERVICE.to_string(), service.to_string()),
                (L_WORKDIR.to_string(), format!("/home/me/{project}")),
                (
                    L_FILES.to_string(),
                    format!("/home/me/{project}/compose.yaml"),
                ),
            ]),
            ..Default::default()
        }
    }

    fn remember(a: &mut App, name: &str, dir: &str) {
        let p = Project {
            key: ProjectKey {
                endpoint: EP.into(),
                name: name.into(),
            },
            working_dir: PathBuf::from(dir),
            config_files: vec![PathBuf::from(format!("{dir}/compose.yaml"))],
            services: BTreeSet::new(),
            container_ids: vec!["gone".into()],
            status: ProjectStatus::Down,
        };
        a.remembered.observe(&[p], 0);
    }

    fn not_gone(p: &Path) -> bool {
        !p.starts_with("/gone")
    }

    /// shop: running 2/3, blog: down (remembered), old: compose file missing (remembered).
    fn compose_app() -> App {
        let mut a = App::new(&Config::default());
        a.engine.host = EP.into();
        a.file_exists = not_gone;
        a.compose = ComposeAvail::Ready;
        remember(&mut a, "blog", "/home/me/blog");
        remember(&mut a, "old", "/gone/old");
        a.on_update(StoreUpdate::ReplaceContainers(vec![
            svc("s1", "shop", "web", "running"),
            svc("s2", "shop", "db", "running"),
            svc("s3", "shop", "worker", "exited"),
        ]));
        a.goto(ViewKind::Compose);
        a
    }

    /// compose_app plus three down projects p-a, p-b, p-c, in bulk mode.
    fn bulk_app() -> App {
        let mut a = compose_app();
        for n in ["p-a", "p-b", "p-c"] {
            remember(&mut a, n, &format!("/home/me/{n}"));
        }
        a.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert!(a.bulk_mode);
        a
    }

    fn filter(a: &mut App, f: &str) {
        a.handle_key(key('/'));
        for c in f.chars() {
            a.handle_key(key(c));
        }
        a.handle_key(code(KeyCode::Enter));
    }

    fn open_dialog(a: &App) -> &crate::ui::app::Dialog {
        match &a.mode {
            Mode::Dialog(d) => d,
            m => panic!("no dialog: {m:?} / {:?}", a.status),
        }
    }

    fn plan_of(d: &crate::ui::app::Dialog) -> &crate::ui::bulk::Plan {
        match &d.on_confirm {
            crate::ui::app::DialogAction::Bulk(p) => p,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn bulk_d_lists_every_filtered_project_and_asks() {
        let mut a = bulk_app();
        filter(&mut a, "p-");
        a.take_requests();
        a.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT));
        let d = open_dialog(&a);
        assert_eq!(d.names, vec!["p-a", "p-b", "p-c"]);
        assert_eq!(d.title, "Bulk down (3 projects)");
        assert_eq!(d.body[0], "Down 3 projects matching /p-?");
        assert!(d.checkboxes.is_empty(), "D has no flags");
        assert!(a.take_requests().is_empty());
    }

    #[test]
    fn bulk_small_d_offers_the_down_flags() {
        let mut a = bulk_app();
        filter(&mut a, "p-");
        a.handle_key(key('d'));
        assert_eq!(open_dialog(&a).checkboxes.len(), 2);
        assert_eq!(open_dialog(&a).names.len(), 3);
    }

    #[test]
    fn bulk_without_filter_says_all() {
        let mut a = bulk_app();
        a.handle_key(key('D'));
        assert_eq!(open_dialog(&a).body[0], "Down all 6 projects?");
    }

    #[test]
    fn bulk_up_skips_missing_compose_files() {
        let mut a = bulk_app();
        a.handle_key(key('u'));
        let d = open_dialog(&a);
        assert!(!d.names.contains(&"old".to_string()), "{:?}", d.names);
        assert_eq!(d.names.len(), 5);
        assert!(
            d.body
                .contains(&"1 skipped: compose file missing".to_string()),
            "{:?}",
            d.body
        );
    }

    #[test]
    fn bulk_forget_skips_projects_that_are_not_down() {
        let mut a = bulk_app();
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let d = open_dialog(&a);
        assert!(!d.names.contains(&"shop".to_string()), "{:?}", d.names);
        assert!(
            d.body.contains(&"1 skipped: not down".to_string()),
            "{:?}",
            d.body
        );
    }

    #[test]
    fn bulk_dialog_opens_on_cancel() {
        let mut a = bulk_app();
        a.take_requests();
        a.handle_key(key('D'));
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(a.mode, Mode::Normal);
        assert!(a.take_requests().is_empty());
    }

    #[test]
    fn bulk_with_nothing_matching_only_says_so() {
        let mut a = bulk_app();
        filter(&mut a, "zzz");
        a.handle_key(key('D'));
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(a.status.as_ref().unwrap().text, "no projects match");
    }

    #[test]
    fn bulk_restart_skips_projects_without_containers_and_may_skip_all() {
        let mut a = bulk_app();
        filter(&mut a, "p-");
        a.handle_key(key('r'));
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "nothing to restart: 3 skipped (no containers)"
        );
    }

    #[test]
    fn bulk_cli_keys_need_compose() {
        let mut a = bulk_app();
        a.compose = ComposeAvail::Unavailable("docker compose not found on PATH".into());
        a.handle_key(key('D'));
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "docker compose not found on PATH"
        );
    }

    #[test]
    fn set_is_frozen_at_confirmation() {
        let mut a = bulk_app();
        filter(&mut a, "p-");
        a.handle_key(key('D'));
        // the list changes behind the dialog
        a.filters.clear();
        a.remembered.forget(&ProjectKey {
            endpoint: EP.into(),
            name: "p-a".into(),
        });
        let names: Vec<_> = plan_of(open_dialog(&a))
            .projects
            .iter()
            .map(|p| p.key.name.clone())
            .collect();
        assert_eq!(names, vec!["p-a", "p-b", "p-c"]);
    }

    #[test]
    fn enter_still_opens_containers_in_bulk_mode() {
        let mut a = bulk_app();
        select(&mut a, "shop");
        a.handle_key(code(KeyCode::Enter));
        assert!(matches!(
            a.screen(),
            Screen::List(ViewKind::Containers { .. })
        ));
        assert!(a.bulk_mode);
    }

    fn ep(host: &str) -> crate::docker::endpoint::Endpoint {
        crate::docker::endpoint::Endpoint {
            context: None,
            host: host.into(),
            tls: None,
            skip_tls_verify: false,
            source: crate::docker::endpoint::Source::HostFlag,
        }
    }

    /// The bulk runs among `reqs`: (output, endpoint host, work).
    fn runs(reqs: &[Request]) -> Vec<(usize, String, crate::ui::bulk::Work)> {
        reqs.iter()
            .filter_map(|r| match r {
                Request::BulkRun {
                    output,
                    endpoint,
                    work,
                } => Some((*output, endpoint.host.clone(), work.clone())),
                _ => None,
            })
            .collect()
    }

    /// bulk_app on engine A with the stop limit 2, filter "p-", bulk D confirmed.
    fn bulk_down_started() -> App {
        let mut a = bulk_app();
        a.engine.endpoint = Some(ep("tcp://a:2375"));
        a.config.bulk_limit_stop = 2;
        filter(&mut a, "p-");
        a.take_requests();
        a.handle_key(key('D'));
        confirm_dialog(&mut a);
        a
    }

    #[test]
    fn confirming_starts_up_to_the_limit_with_the_endpoint() {
        let mut a = bulk_down_started();
        let r = runs(&a.take_requests());
        assert_eq!(r.len(), 2, "limit 2");
        for (_, host, work) in &r {
            assert_eq!(host, "tcp://a:2375");
            assert!(
                matches!(work, crate::ui::bulk::Work::Compose(ComposeOp::Down(o), _) if o.remove_orphans && !o.volumes),
                "{work:?}"
            );
        }
        assert_eq!(
            a.screen(),
            &Screen::List(ViewKind::Compose),
            "no output screen"
        );
    }

    #[test]
    fn queued_items_keep_the_confirmed_endpoint_after_a_switch() {
        let mut a = bulk_down_started();
        let first = runs(&a.take_requests())[0].0;
        a.on_switched(Some("other".into()), "tcp://b:2375".into());
        a.engine.endpoint = Some(ep("tcp://b:2375"));
        a.take_requests();
        a.on_msg(crate::ui::app::AppMsg::OutputDone(first, Ok(())));
        let r = runs(&a.take_requests());
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1, "tcp://a:2375");
    }

    #[test]
    fn one_summary_status_when_the_bulk_finishes() {
        use crate::ui::app::AppMsg::OutputDone;
        let mut a = bulk_down_started();
        let r = runs(&a.take_requests());
        a.on_msg(OutputDone(r[0].0, Ok(())));
        let third = runs(&a.take_requests())[0].0;
        a.on_msg(OutputDone(r[1].0, Err("exit code 1".into())));
        assert!(
            a.status
                .as_ref()
                .is_none_or(|s| !s.text.contains("compose down p-")),
            "{:?}",
            a.status
        );
        a.on_msg(OutputDone(third, Ok(())));
        let s = a.status.as_ref().unwrap();
        assert_eq!(s.text, "bulk down: 2 done, 1 failed");
        assert!(s.error);
    }

    #[test]
    fn second_bulk_is_refused_while_one_runs() {
        let mut a = bulk_down_started();
        a.handle_key(key('u'));
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "a bulk down is still running"
        );
    }

    #[test]
    fn bulk_restart_uses_the_api_with_container_ids() {
        let mut a = bulk_app();
        a.engine.endpoint = Some(ep("tcp://a:2375"));
        filter(&mut a, "shop");
        a.take_requests();
        a.handle_key(key('r'));
        confirm_dialog(&mut a);
        let r = runs(&a.take_requests());
        assert_eq!(r.len(), 1);
        let crate::ui::bulk::Work::Api(Action::ProjectRestart { name, ids }) = &r[0].2 else {
            panic!("{:?}", r[0].2)
        };
        assert_eq!(name, "shop");
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn bulk_forget_forgets_at_once() {
        let mut a = bulk_app();
        a.engine.endpoint = Some(ep("tcp://a:2375"));
        filter(&mut a, "p-");
        a.take_requests();
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        confirm_dialog(&mut a);
        assert!(runs(&a.take_requests()).is_empty());
        for n in ["p-a", "p-b", "p-c"] {
            assert!(a.project(n).is_none(), "{n} forgotten");
        }
        assert_eq!(a.status.as_ref().unwrap().text, "forgot 3 projects");
    }

    #[test]
    fn bulk_d_dialog_flags_apply_to_all() {
        let mut a = bulk_app();
        a.engine.endpoint = Some(ep("tcp://a:2375"));
        filter(&mut a, "p-");
        a.take_requests();
        a.handle_key(key('d'));
        a.handle_key(code(KeyCode::Up));
        a.handle_key(code(KeyCode::Up)); // Cancel → volumes box
        a.handle_key(key(' '));
        confirm_dialog(&mut a);
        let r = runs(&a.take_requests());
        assert_eq!(r.len(), 3);
        for (_, _, w) in r {
            assert!(
                matches!(&w, crate::ui::bulk::Work::Compose(ComposeOp::Down(o), _) if o.volumes && o.remove_orphans && o.rmi == Rmi::None),
                "{w:?}"
            );
        }
    }

    #[test]
    fn bulk_needs_a_connection() {
        let mut a = bulk_app(); // engine.endpoint is None
        filter(&mut a, "p-");
        a.handle_key(key('D'));
        confirm_dialog(&mut a);
        assert!(runs(&a.take_requests()).is_empty());
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "not connected to a Docker engine"
        );
    }

    fn screen_text(a: &mut App) -> String {
        crate::ui::testing::render_to_string(a, 160, 14)
    }

    /// bulk_down_started with all three running at once (limit 3) or queued (limit 1).
    fn bulk_down_with_limit(limit: usize) -> App {
        let mut a = bulk_app();
        a.engine.endpoint = Some(ep("tcp://a:2375"));
        a.config.bulk_limit_stop = limit;
        filter(&mut a, "p-");
        a.take_requests();
        a.handle_key(key('D'));
        confirm_dialog(&mut a);
        a
    }

    #[test]
    fn rows_show_bulk_states() {
        let mut a = bulk_down_with_limit(1);
        let t = screen_text(&mut a);
        assert!(t.contains("▶ down…"), "{t}");
        assert_eq!(t.matches("· queued").count(), 2, "{t}");
        assert!(t.contains("BULK down ✓ 0 ✗ 0 ▶ 1 · 2"), "{t}");
    }

    #[test]
    fn failed_rows_keep_their_compose_status_and_the_filter_sees_it() {
        use crate::ui::app::AppMsg::OutputDone;
        let mut a = bulk_down_with_limit(3);
        let r = runs(&a.take_requests());
        a.on_msg(OutputDone(r[0].0, Err("exit code 1".into())));
        let t = screen_text(&mut a);
        assert!(t.contains("down ✗"), "{t}");
        assert!(!t.contains("failed (exit"), "{t}");
        a.filters.clear();
        filter(&mut a, "down");
        let ids: Vec<_> = a
            .visible_rows(&ViewKind::Compose)
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert!(ids.contains(&"p-a".to_string()), "{ids:?}");
    }

    #[test]
    fn leaving_bulk_mode_clears_the_bulk_states() {
        use crate::ui::app::AppMsg::OutputDone;
        let mut a = bulk_down_with_limit(3);
        let r = runs(&a.take_requests());
        a.on_msg(OutputDone(r[0].0, Err("exit code 1".into())));
        a.on_msg(OutputDone(r[1].0, Ok(())));
        a.on_msg(OutputDone(r[2].0, Ok(())));
        let t = screen_text(&mut a);
        assert!(t.contains("down ✗"), "{t}");
        assert!(t.contains("BULK down ✓ 2 ✗ 1 ▶ 0 · 0"), "{t}");
        a.handle_key(code(KeyCode::Esc)); // clears the filter
        a.handle_key(code(KeyCode::Esc)); // leaves bulk mode
        assert!(!a.bulk_mode);
        let t = screen_text(&mut a);
        assert!(!t.contains('✗') && !t.contains("✓ 2"), "cleared: {t}");
        assert_eq!(a.screen(), &Screen::List(ViewKind::Compose));
        select(&mut a, "p-a");
        a.handle_key(key('o'));
        assert_eq!(a.screen(), &Screen::Output(r[0].0), "output still there");
    }

    #[test]
    fn a_bulk_finishing_outside_bulk_mode_clears_its_states() {
        use crate::ui::app::AppMsg::OutputDone;
        let mut a = bulk_down_with_limit(3);
        let r = runs(&a.take_requests());
        a.on_msg(OutputDone(r[0].0, Err("exit code 1".into())));
        a.set_bulk_mode(false);
        assert!(
            screen_text(&mut a).contains("down ✗"),
            "still running: progress stays"
        );
        a.on_msg(OutputDone(r[1].0, Ok(())));
        a.on_msg(OutputDone(r[2].0, Ok(())));
        let t = screen_text(&mut a);
        assert!(!t.contains('✗'), "{t}");
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "bulk down: 2 done, 1 failed",
            "the summary still says what happened"
        );
    }

    #[test]
    fn done_rows_show_their_normal_status() {
        use crate::ui::app::AppMsg::OutputDone;
        let mut a = bulk_down_with_limit(3);
        let r = runs(&a.take_requests());
        a.on_msg(OutputDone(r[0].0, Ok(())));
        let t = screen_text(&mut a);
        let row = t.lines().find(|l| l.contains("p-a")).unwrap();
        assert!(row.contains("down") && !row.contains('▶'), "{row}");
    }

    #[test]
    fn overlay_hidden_on_another_engine() {
        let mut a = bulk_down_with_limit(1);
        a.engine.endpoint = Some(ep("tcp://b:2375"));
        let t = screen_text(&mut a);
        assert!(!t.contains("· queued") && !t.contains('▶'), "{t}");
    }

    #[test]
    fn running_totals_show_with_bulk_mode_off() {
        let mut a = bulk_down_with_limit(1);
        a.handle_key(code(KeyCode::Right));
        a.handle_key(code(KeyCode::Left)); // back to compose: bulk mode is off now
        assert!(!a.bulk_mode);
        let t = screen_text(&mut a);
        assert!(
            t.contains("down ✓ 0 ✗ 0 ▶ 1 · 2") && !t.contains("BULK"),
            "{t}"
        );
    }

    #[test]
    fn ctrl_b_while_running_cancels_the_queue() {
        let mut a = bulk_down_with_limit(1);
        a.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "bulk down cancelled: 2 not started"
        );
        assert!(a.bulk_mode, "mode unchanged");
        let t = screen_text(&mut a);
        assert_eq!(t.matches("down ·").count(), 2, "status kept, marked: {t}");
        assert!(!t.contains("· cancelled"), "{t}");
        assert!(t.contains('▶'), "the running one keeps running: {t}");
    }

    #[test]
    fn progress_shows_again_after_switching_back_to_the_engine() {
        let mut a = bulk_down_with_limit(1);
        // the same engine, reached again via :ctx (the endpoint now says where it came from)
        let mut again = ep("tcp://a:2375");
        again.source = crate::docker::endpoint::Source::ContextFlag;
        a.engine.endpoint = Some(again);
        a.goto(ViewKind::Compose);
        let t = screen_text(&mut a);
        assert!(t.contains("▶ down…"), "{t}");
    }

    #[test]
    fn ctrl_b_hint_says_cancel_while_a_bulk_runs() {
        let mut a = bulk_down_with_limit(1);
        let t = screen_text(&mut a);
        assert!(t.contains("cancel bulk"), "{t}");
        assert!(!t.contains("bulk off"), "{t}");
    }

    #[test]
    fn ctrl_b_on_another_engine_toggles_instead_of_cancelling_an_unseen_bulk() {
        let mut a = bulk_down_with_limit(1);
        a.engine.endpoint = Some(ep("tcp://b:2375"));
        a.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert!(!a.bulk_mode, "toggled off");
        assert!(a.bulk.as_ref().unwrap().is_running());
        assert_eq!(
            a.bulk.as_ref().unwrap().totals().queued,
            2,
            "nothing cancelled"
        );
    }

    #[test]
    fn esc_clears_the_filter_then_ends_bulk_mode() {
        let mut a = bulk_app();
        filter(&mut a, "p-");
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.filter_of(&ViewKind::Compose), "");
        assert!(a.bulk_mode, "first esc only clears the filter");
        a.handle_key(code(KeyCode::Esc));
        assert!(!a.bulk_mode, "second esc ends bulk mode");
        assert_eq!(a.screen(), &Screen::List(ViewKind::Compose));
    }

    #[test]
    fn esc_ends_bulk_mode_without_touching_a_running_bulk() {
        let mut a = bulk_down_with_limit(1);
        a.filters.clear();
        a.handle_key(code(KeyCode::Esc));
        assert!(!a.bulk_mode);
        assert_eq!(
            a.bulk.as_ref().unwrap().totals().queued,
            2,
            "nothing cancelled"
        );
    }

    #[test]
    fn o_opens_the_projects_latest_output() {
        let mut a = bulk_down_with_limit(3);
        let r = runs(&a.take_requests());
        select(&mut a, "p-a");
        a.handle_key(key('o'));
        assert_eq!(a.screen(), &Screen::Output(r[0].0));
        a.pop();
        a.filters.clear();
        select(&mut a, "blog");
        a.handle_key(key('o'));
        assert_eq!(a.status.as_ref().unwrap().text, "no output for blog yet");
    }

    fn select(a: &mut App, name: &str) {
        let i = a
            .visible_rows(&ViewKind::Compose)
            .iter()
            .position(|r| r.id == name)
            .unwrap();
        a.select(ViewKind::Compose, i);
    }

    fn shop_key() -> ProjectKey {
        ProjectKey {
            endpoint: EP.into(),
            name: "shop".into(),
        }
    }

    /// Move focus past the checkboxes to the buttons, pick "OK", confirm.
    fn confirm_dialog(a: &mut App) -> Effect {
        let Mode::Dialog(d) = &a.mode else {
            panic!("no dialog: {:?}", a.mode)
        };
        for _ in 0..d.checkboxes.len() {
            a.handle_key(code(KeyCode::Down));
        }
        a.handle_key(code(KeyCode::Right));
        a.handle_key(code(KeyCode::Enter))
    }

    #[test]
    fn container_bursts_update_remembered_projects_once_per_batch() {
        let mut a = App::new(&Config::default());
        a.engine.host = "unix:///test.sock".into();
        for i in 0..50 {
            a.on_update(StoreUpdate::UpsertContainer(svc(
                &format!("{i}"),
                "shop",
                "web",
                "running",
            )));
        }
        assert!(a.remembered.projects.is_empty(), "not rebuilt per update");
        a.after_updates();
        assert_eq!(
            a.remembered.projects.len(),
            1,
            "one flush records the project"
        );
    }

    #[test]
    fn compose_view_snapshot() {
        let mut a = compose_app();
        insta::assert_snapshot!(crate::ui::testing::render_to_string(&mut a, 120, 8));
    }

    #[test]
    fn down_dialog_defaults() {
        let mut a = compose_app();
        select(&mut a, "shop");
        a.take_requests();
        a.handle_key(key('d'));
        let Mode::Dialog(d) = &a.mode else {
            panic!("no dialog")
        };
        assert_eq!(
            d.checkboxes,
            vec![
                ("remove volumes (-v)".to_string(), false),
                ("remove images (--rmi local)".to_string(), false)
            ]
        );
        confirm_dialog(&mut a);
        let reqs = a.take_requests();
        let [
            Request::Compose {
                output,
                op: ComposeOp::Down(opts),
                project,
            },
        ] = &reqs[..]
        else {
            panic!("{reqs:?}")
        };
        assert_eq!(
            opts,
            &DownOptions {
                volumes: false,
                remove_orphans: true,
                rmi: Rmi::None,
                timeout: None
            }
        );
        assert_eq!(project.key, shop_key());
        assert_eq!(a.screen(), &Screen::Output(*output));
    }

    #[test]
    fn down_dialog_checkboxes_map_to_flags() {
        let mut a = compose_app();
        select(&mut a, "shop");
        a.take_requests();
        a.handle_key(key('d'));
        a.handle_key(code(KeyCode::Up));
        a.handle_key(code(KeyCode::Up)); // Cancel → volumes box
        a.handle_key(key(' '));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(key(' '));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(code(KeyCode::Right));
        a.handle_key(code(KeyCode::Enter));
        let reqs = a.take_requests();
        let [
            Request::Compose {
                op: ComposeOp::Down(opts),
                ..
            },
        ] = &reqs[..]
        else {
            panic!("{reqs:?}")
        };
        assert!(opts.volumes && opts.remove_orphans);
        assert_eq!(opts.rmi, Rmi::Local);
    }

    #[test]
    fn cli_keys_disabled_without_compose() {
        let mut a = compose_app();
        a.compose = ComposeAvail::Unavailable("docker compose not found on PATH".into());
        select(&mut a, "shop");
        a.take_requests();
        for c in ['u', 'd', 'D', 'R', 'p', 'b'] {
            a.status = None;
            assert_eq!(a.handle_key(key(c)), Effect::None);
            assert_eq!(
                a.status.as_ref().map(|s| s.text.as_str()),
                Some("docker compose not found on PATH"),
                "key {c}"
            );
            assert_eq!(a.mode, Mode::Normal, "key {c}");
        }
        assert!(a.take_requests().is_empty());
        a.push(Screen::Help);
        let t = crate::ui::testing::render_to_string(&mut a, 120, 30);
        assert!(
            t.contains("up (unavailable: docker compose not found on PATH)"),
            "{t}"
        );
    }

    fn output_text(a: &App) -> String {
        let o = a.outputs.last().expect("an output panel");
        o.lines
            .iter()
            .map(|l| l.text.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Like `docker compose` run in the project folder: a saved file that was deleted since
    /// (e.g. compose.override.yml) is left out instead of failing the whole command.
    #[test]
    fn compose_commands_skip_saved_files_that_no_longer_exist() {
        let mut a = compose_app();
        let mut c = svc("c1", "cc", "web", "running");
        c.labels.insert(
            L_FILES.into(),
            "/home/me/cc/compose.yml,/gone/cc/compose.override.yml".into(),
        );
        a.on_update(StoreUpdate::UpsertContainer(c));
        select(&mut a, "cc");
        a.take_requests();
        a.handle_key(key('p'));
        let reqs = a.take_requests();
        let [Request::Compose { project, .. }] = &reqs[..] else {
            panic!("{reqs:?}")
        };
        assert_eq!(
            project.config_files,
            [PathBuf::from("/home/me/cc/compose.yml")]
        );
        let out = output_text(&a);
        assert!(
            out.contains("skipping missing compose file /gone/cc/compose.override.yml"),
            "{out}"
        );
    }

    /// `docker compose -p NAME down` works without any compose file (compose finds the
    /// project's resources by label), so D stays available when all files are gone.
    #[test]
    fn down_works_when_all_compose_files_are_gone() {
        let mut a = compose_app();
        select(&mut a, "old");
        a.take_requests();
        a.handle_key(key('d'));
        assert!(
            matches!(a.mode, Mode::Dialog(_)),
            "dialog opens: {:?}",
            a.status
        );
        a.handle_key(code(KeyCode::Down));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(code(KeyCode::Right));
        a.handle_key(code(KeyCode::Enter));
        let reqs = a.take_requests();
        let [
            Request::Compose {
                op: ComposeOp::Down(_),
                project,
                ..
            },
        ] = &reqs[..]
        else {
            panic!("{reqs:?}")
        };
        assert!(
            project.config_files.is_empty(),
            "{:?}",
            project.config_files
        );
        assert_eq!(
            project.working_dir,
            PathBuf::new(),
            "gone folder is not passed either"
        );
        let out = output_text(&a);
        assert!(
            out.contains("skipping missing compose file /gone/old/compose.yaml"),
            "{out}"
        );
    }

    /// D is the quick down: no dialog, same flags as the dialog's defaults.
    #[test]
    fn shift_d_downs_without_asking() {
        let mut a = compose_app();
        select(&mut a, "shop");
        a.take_requests();
        a.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT));
        assert_eq!(a.mode, Mode::Normal, "no dialog");
        let reqs = a.take_requests();
        let [
            Request::Compose {
                op: ComposeOp::Down(opts),
                project,
                ..
            },
        ] = &reqs[..]
        else {
            panic!("{reqs:?}")
        };
        assert_eq!(
            opts,
            &DownOptions {
                volumes: false,
                remove_orphans: true,
                rmi: Rmi::None,
                timeout: None
            }
        );
        assert_eq!(project.key, shop_key());
        assert!(matches!(a.screen(), Screen::Output(_)));
    }

    #[test]
    fn shift_r_recreates() {
        let mut a = compose_app();
        select(&mut a, "shop");
        a.take_requests();
        a.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        let reqs = a.take_requests();
        assert!(
            matches!(&reqs[..], [Request::Compose { op: ComposeOp::Recreate, project, .. }] if project.key == shop_key()),
            "{reqs:?}"
        );
        assert!(matches!(a.screen(), Screen::Output(_)));
    }

    #[test]
    fn shift_r_disabled_when_file_missing() {
        let mut a = compose_app();
        select(&mut a, "old");
        a.take_requests();
        a.handle_key(key('R'));
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "compose file missing: /gone/old/compose.yaml"
        );
        assert!(a.take_requests().is_empty());
    }

    #[test]
    fn u_disabled_when_file_missing() {
        let mut a = compose_app();
        select(&mut a, "old");
        a.take_requests();
        a.handle_key(key('u'));
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "compose file missing: /gone/old/compose.yaml"
        );
        assert!(a.take_requests().is_empty());
    }

    #[test]
    fn u_on_down_project_runs_up_detached() {
        let mut a = compose_app();
        select(&mut a, "blog");
        a.take_requests();
        a.handle_key(key('u'));
        let reqs = a.take_requests();
        assert!(
            matches!(&reqs[..], [Request::Compose { op: ComposeOp::Up, project, .. }] if project.key.name == "blog"),
            "{reqs:?}"
        );
        assert!(matches!(a.screen(), Screen::Output(_)));
    }

    #[test]
    fn enter_opens_filtered_containers() {
        let mut a = compose_app();
        select(&mut a, "shop");
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(
            a.screen(),
            &Screen::List(ViewKind::Containers {
                project: Some(shop_key())
            })
        );
        assert_eq!(
            a.visible_rows(&ViewKind::Containers {
                project: Some(shop_key())
            })
            .len(),
            3
        );
    }

    #[test]
    fn l_opens_project_logs() {
        let mut a = compose_app();
        select(&mut a, "shop");
        a.take_requests();
        a.handle_key(key('l'));
        let reqs = a.take_requests();
        let [Request::StartLogs { ids, .. }] = &reqs[..] else {
            panic!("{reqs:?}")
        };
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn x_starts_all_when_any_stopped() {
        let mut a = compose_app();
        select(&mut a, "shop");
        match a.handle_key(key('x')) {
            Effect::Dispatch(Action::ProjectStart { name, ids }) => {
                assert_eq!(name, "shop");
                assert_eq!(ids.len(), 3);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ctrl_d_on_down_project_forgets() {
        let mut a = compose_app();
        select(&mut a, "shop");
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(a.mode, Mode::Normal, "running projects can't be forgotten");
        assert!(
            a.status
                .as_ref()
                .unwrap()
                .text
                .contains("only down projects")
        );
        select(&mut a, "blog");
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        confirm_dialog(&mut a);
        assert!(!a.projects().iter().any(|p| p.key.name == "blog"));
        assert!(a.projects().iter().any(|p| p.key.name == "old"));
    }

    #[test]
    fn output_streams_and_reports_completion_after_esc() {
        let mut a = compose_app();
        select(&mut a, "blog");
        a.handle_key(key('u'));
        let Screen::Output(i) = a.screen().clone() else {
            panic!()
        };
        a.on_msg(crate::ui::app::AppMsg::Output(
            i,
            "Container blog-web-1 Started".into(),
        ));
        let t = crate::ui::testing::render_to_string(&mut a, 100, 10);
        assert!(t.contains("Container blog-web-1 Started"), "{t}");
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.screen(), &Screen::List(ViewKind::Compose));
        a.on_msg(crate::ui::app::AppMsg::OutputDone(i, Ok(())));
        assert!(
            a.status
                .as_ref()
                .unwrap()
                .text
                .contains("compose up blog: done"),
            "{:?}",
            a.status
        );
        assert_eq!(a.outputs[i].ok, Some(true));
    }

    #[test]
    fn remembered_saved_throttled() {
        let mut a = compose_app();
        a.remembered_path = Some(PathBuf::from("/tmp/never-written.json"));
        a.take_requests();
        a.on_update(StoreUpdate::UpsertContainer(svc(
            "n1", "new1", "web", "running",
        )));
        a.after_updates();
        let saves = |a: &mut App| {
            a.take_requests()
                .into_iter()
                .filter(|r| matches!(r, Request::SaveRemembered(..)))
                .count()
        };
        assert_eq!(saves(&mut a), 1);
        a.on_update(StoreUpdate::UpsertContainer(svc(
            "n2", "new2", "web", "running",
        )));
        a.after_updates();
        a.on_tick();
        assert_eq!(saves(&mut a), 0, "second save within 5s is deferred");
    }
}
