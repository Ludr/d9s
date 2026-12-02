//! Docker contexts; switching is for this session only (never written to the Docker config).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Constraint;
use ratatui::style::{Color, Style};

use crate::docker::endpoint::{ContextInfo, Endpoint, ResolveInput, resolve_named};
use crate::ui::app::{App, Effect};
use crate::ui::table::{ListRow, ListSpec};

/// The context this session uses: the switched-to one, else what the config says is current.
fn is_current(app: &App, c: &ContextInfo) -> bool {
    match &app.engine.context {
        Some(name) => *name == c.name,
        None => c.current,
    }
}

pub fn spec(app: &App) -> ListSpec {
    let rows = app
        .contexts
        .iter()
        .map(|c| {
            let current = is_current(app, c);
            ListRow {
                id: c.name.clone(),
                cells: vec![
                    if current {
                        format!("{}*", c.name)
                    } else {
                        c.name.clone()
                    },
                    c.description.clone(),
                    c.host.clone(),
                    c.unsupported_reason.clone().unwrap_or_default(),
                ],
                style: if !c.supported {
                    Style::new().fg(Color::DarkGray)
                } else if current {
                    Style::new().fg(Color::Cyan).bold()
                } else {
                    Style::new()
                },
            }
        })
        .collect();
    ListSpec {
        headers: vec!["NAME", "DESCRIPTION", "ENDPOINT", "NOTE"],
        widths: vec![
            Constraint::Fill(2),
            Constraint::Fill(3),
            Constraint::Fill(4),
            Constraint::Fill(3),
        ],
        rows,
    }
}

/// Resolve a context by name for a switch. Only reads the Docker config.
pub fn switch_endpoint(input: &ResolveInput, name: &str) -> Result<Endpoint, String> {
    resolve_named(input, name).map_err(|e| e.to_string())
}

pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    if k.code != KeyCode::Enter {
        return None;
    }
    let name = app.selected_id()?;
    let c = app.contexts.iter().find(|c| c.name == name)?.clone();
    if !c.supported {
        let why = c
            .unsupported_reason
            .unwrap_or_else(|| "not supported".into());
        app.set_status(format!("{name}: {why}"), true);
        return Some(Effect::None);
    }
    // Re-entering the current context reconnects when it isn't connected (e.g. the engine was
    // down at startup and has come up since).
    let connected = matches!(app.store.conn, crate::store::ConnState::Connected);
    if is_current(app, &c) && connected {
        app.set_status(format!("already using {name}"), false);
        return Some(Effect::None);
    }
    Some(Effect::SwitchContext(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::docker::endpoint::context_hash;
    use crate::store::{ContainerRow, StoreUpdate};
    use crate::ui::app::{App, Effect, Screen, ViewKind};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::collections::HashMap;
    use std::path::Path;

    fn ctx(name: &str, host: &str, current: bool) -> ContextInfo {
        let ssh = host.starts_with("ssh://");
        ContextInfo {
            name: name.into(),
            host: host.into(),
            description: if name == "default" {
                "Current DOCKER_HOST based configuration".into()
            } else {
                String::new()
            },
            current,
            supported: !ssh,
            unsupported_reason: ssh
                .then(|| "ssh contexts are not supported in this version".into()),
        }
    }

    fn machine_contexts() -> Vec<ContextInfo> {
        vec![
            ctx(
                "colima",
                "unix:///Users/me/.colima/default/docker.sock",
                true,
            ),
            ctx(
                "colima-livekit",
                "unix:///Users/me/.colima/livekit/docker.sock",
                false,
            ),
            ctx("default", "unix:///var/run/docker.sock", false),
            ctx(
                "desktop-linux",
                "unix:///Users/me/.docker/run/docker.sock",
                false,
            ),
            ctx("nas", "ssh://me@nas", false),
        ]
    }

    fn contexts_app() -> App {
        let mut a = App::new(&Config::default());
        a.engine.context = Some("colima".into());
        a.goto(ViewKind::Contexts);
        a.on_msg(crate::ui::app::AppMsg::Contexts(Ok(machine_contexts())));
        a
    }

    fn select(a: &mut App, name: &str) {
        let i = a
            .visible_rows(&ViewKind::Contexts)
            .iter()
            .position(|r| r.id == name)
            .unwrap();
        a.select(ViewKind::Contexts, i);
    }

    fn enter() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    }

    #[test]
    fn opening_view_requests_fresh_list() {
        let mut a = App::new(&Config::default());
        a.take_requests();
        a.goto(ViewKind::Contexts);
        assert!(
            a.take_requests()
                .contains(&crate::ui::app::Request::ListContexts)
        );
    }

    #[test]
    fn enter_on_supported_emits_switch() {
        let mut a = contexts_app();
        select(&mut a, "desktop-linux");
        assert_eq!(
            a.handle_key(enter()),
            Effect::SwitchContext("desktop-linux".into())
        );
    }

    #[test]
    fn enter_on_current_does_nothing() {
        let mut a = contexts_app();
        a.on_update(StoreUpdate::Conn(crate::store::ConnState::Connected));
        select(&mut a, "colima");
        assert_eq!(a.handle_key(enter()), Effect::None);
        assert!(
            a.status
                .as_ref()
                .unwrap()
                .text
                .contains("already using colima")
        );
    }

    #[test]
    fn enter_on_current_context_reconnects_when_not_connected() {
        let mut a = contexts_app();
        a.on_update(StoreUpdate::Conn(crate::store::ConnState::Disconnected {
            error: "no socket".into(),
        }));
        select(&mut a, "colima");
        assert_eq!(
            a.handle_key(enter()),
            Effect::SwitchContext("colima".into())
        );
        a.on_update(StoreUpdate::Conn(crate::store::ConnState::Connecting));
        assert_eq!(
            a.handle_key(enter()),
            Effect::SwitchContext("colima".into()),
            "never connected yet"
        );
    }

    #[test]
    fn enter_on_ssh_shows_reason() {
        let mut a = contexts_app();
        select(&mut a, "nas");
        assert_eq!(a.handle_key(enter()), Effect::None);
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "nas: ssh contexts are not supported in this version"
        );
    }

    #[test]
    fn switch_resets_nav_and_clears_store() {
        let mut a = contexts_app();
        a.on_update(StoreUpdate::ReplaceContainers(vec![ContainerRow {
            id: "c1".into(),
            ..Default::default()
        }]));
        a.push(Screen::Help);
        a.engine.version = Some("29.5.2".into());
        a.on_switched(
            Some("desktop-linux".into()),
            "unix:///Users/me/.docker/run/docker.sock".into(),
        );
        assert_eq!(
            a.nav,
            vec![Screen::List(ViewKind::Containers { project: None })]
        );
        assert!(a.store.containers.is_empty());
        assert_eq!(a.engine.context.as_deref(), Some("desktop-linux"));
        assert_eq!(a.engine.version, None);
        assert!(a.status.as_ref().unwrap().text.contains("desktop-linux"));
    }

    fn write_ctx(docker: &Path, name: &str, host: &str) {
        let meta = docker.join("contexts/meta").join(context_hash(name));
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("meta.json"),
            format!(r#"{{"Name":"{name}","Metadata":{{}},"Endpoints":{{"docker":{{"Host":"{host}","SkipTLSVerify":false}}}}}}"#),
        )
        .unwrap();
    }

    #[test]
    fn switch_does_not_modify_docker_config() {
        let home = tempfile::tempdir().unwrap();
        let docker = home.path().join(".docker");
        std::fs::create_dir_all(&docker).unwrap();
        let cfg = br#"{"auths":{},"credsStore":"desktop","currentContext":"colima"}"#;
        std::fs::write(docker.join("config.json"), cfg).unwrap();
        write_ctx(&docker, "colima", "unix:///nonexistent/colima.sock");
        write_ctx(&docker, "other", "unix:///nonexistent/other.sock");
        let before: Vec<_> = walk(&docker);
        let input = ResolveInput {
            flag_host: None,
            flag_context: None,
            env: HashMap::new(),
            home: home.path().into(),
        };
        let ep = switch_endpoint(&input, "other").unwrap();
        assert_eq!(ep.context.as_deref(), Some("other"));
        let _ = crate::docker::endpoint::list_contexts(&input).unwrap();
        let _ = crate::docker::connect::connect(&ep);
        assert_eq!(std::fs::read(docker.join("config.json")).unwrap(), cfg);
        assert_eq!(
            walk(&docker),
            before,
            "no files added or changed under ~/.docker"
        );
    }

    fn walk(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push((p.display().to_string(), std::fs::read(&p).unwrap()));
            }
        }
        out.sort();
        out
    }

    #[test]
    fn contexts_view_snapshot() {
        let mut a = contexts_app();
        insta::assert_snapshot!(crate::ui::testing::render_to_string(&mut a, 120, 9));
    }
}
