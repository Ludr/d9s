use bollard::models::ContainerInspectResponse;

/// Titled key/value sections, shown by the summary views.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Summary {
    pub sections: Vec<(String, Vec<(String, String)>)>,
}

impl Summary {
    pub fn section(&mut self, title: &str, rows: Vec<(String, String)>) {
        self.sections.push((title.to_string(), rows));
    }
}

fn kv(k: impl Into<String>, v: impl Into<String>) -> (String, String) {
    (k.into(), v.into())
}

pub fn summarize(c: &ContainerInspectResponse) -> Summary {
    let cfg = c.config.clone().unwrap_or_default();
    let st = c.state.clone().unwrap_or_default();
    let hc = c.host_config.clone().unwrap_or_default();
    let ns = c.network_settings.clone().unwrap_or_default();
    let id = c.id.clone().unwrap_or_default();
    let mut s = Summary::default();

    let join = |v: Option<Vec<String>>| v.unwrap_or_default().join(" ");
    let mut general = vec![
        kv(
            "name",
            c.name.clone().unwrap_or_default().trim_start_matches('/'),
        ),
        kv("id", &id[..id.len().min(12)]),
        kv("image", cfg.image.clone().unwrap_or_default()),
    ];
    let ep = join(cfg.entrypoint.clone());
    if !ep.is_empty() {
        general.push(kv("entrypoint", ep));
    }
    general.push(kv("command", join(cfg.cmd.clone())));
    general.push(kv("created", c.created.clone().unwrap_or_default()));
    general.push(kv("started", st.started_at.clone().unwrap_or_default()));
    let rp = hc
        .restart_policy
        .and_then(|r| r.name)
        .map(|n| n.to_string())
        .unwrap_or_default();
    general.push(kv(
        "restart policy",
        if rp.is_empty() { "no".to_string() } else { rp },
    ));
    s.section("General", general);

    let mut state = vec![kv(
        "status",
        st.status.map(|x| x.to_string()).unwrap_or_default(),
    )];
    if st.running != Some(true) {
        state.push(kv(
            "exit code",
            st.exit_code.unwrap_or_default().to_string(),
        ));
        if let Some(f) = st.finished_at.filter(|f| !f.starts_with("0001")) {
            state.push(kv("finished", f));
        }
    }
    if let Some(e) = st.error.filter(|e| !e.is_empty()) {
        state.push(kv("error", e));
    }
    if st.oom_killed == Some(true) {
        state.push(kv("oom killed", "yes"));
    }
    if let Some(h) = st.health {
        state.push(kv(
            "health",
            h.status.map(|x| x.to_string()).unwrap_or_default(),
        ));
        if let Some(last) = h.log.and_then(|l| l.into_iter().last()) {
            let out = last.output.unwrap_or_default().trim().to_string();
            state.push(kv(
                "last check",
                format!("exit {} {out}", last.exit_code.unwrap_or_default()),
            ));
        }
    }
    s.section("State", state);

    let mut ports: Vec<(String, String)> = ns
        .ports
        .unwrap_or_default()
        .into_iter()
        .map(|(port, b)| {
            let to = b
                .unwrap_or_default()
                .into_iter()
                .map(|b| {
                    format!(
                        "{}:{}",
                        b.host_ip.unwrap_or_default(),
                        b.host_port.unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>();
            (
                port,
                if to.is_empty() {
                    "not published".to_string()
                } else {
                    format!("→ {}", to.join(", "))
                },
            )
        })
        .collect();
    ports.sort();
    s.section("Ports", ports);

    let mut env: Vec<(String, String)> = cfg
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|e| match e.split_once('=') {
            Some((k, v)) => kv(k, v),
            None => kv(e, ""),
        })
        .collect();
    env.sort_by(|a, b| a.0.cmp(&b.0));
    s.section("Environment", env);

    let mounts = c
        .mounts
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let src = m.name.or(m.source).unwrap_or_default();
            let typ = m.typ.map(|t| t.to_string()).unwrap_or_default();
            let ro = if m.rw == Some(false) { " (ro)" } else { "" };
            kv(
                m.destination.unwrap_or_default(),
                format!("{typ} {src}{ro}"),
            )
        })
        .collect();
    s.section("Mounts", mounts);

    let mut nets: Vec<(String, String)> = ns
        .networks
        .unwrap_or_default()
        .into_iter()
        .map(|(n, e)| {
            kv(
                n,
                e.ip_address
                    .filter(|ip| !ip.is_empty())
                    .unwrap_or_else(|| "-".into()),
            )
        })
        .collect();
    nets.sort();
    s.section("Networks", nets);

    let mut labels: Vec<(String, String)> = cfg.labels.unwrap_or_default().into_iter().collect();
    labels.sort_by(|a, b| {
        let ca = !a.0.starts_with("com.docker.compose.");
        let cb = !b.0.starts_with("com.docker.compose.");
        ca.cmp(&cb).then_with(|| a.0.cmp(&b.0))
    });
    s.section("Labels", labels);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::{ContainerRow, StoreUpdate};
    use crate::ui::app::{App, AppMsg, DetailKey, DetailResult, Screen};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn fixture(name: &str) -> ContainerInspectResponse {
        let p = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn titles(s: &Summary) -> Vec<&str> {
        s.sections.iter().map(|(t, _)| t.as_str()).collect()
    }

    fn get<'a>(s: &'a Summary, section: &str, key: &str) -> Option<&'a str> {
        s.sections
            .iter()
            .find(|(t, _)| t == section)?
            .1
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn summarize_sections_order() {
        let s = summarize(&fixture("inspect-web.json"));
        assert_eq!(
            titles(&s),
            [
                "General",
                "State",
                "Ports",
                "Environment",
                "Mounts",
                "Networks",
                "Labels"
            ]
        );
        assert_eq!(get(&s, "General", "name"), Some("d9s-fx-web"));
        assert_eq!(get(&s, "General", "restart policy"), Some("unless-stopped"));
        assert_eq!(get(&s, "State", "health"), Some("healthy"));
        assert_eq!(get(&s, "Environment", "FOO"), Some("bar"));
        assert!(get(&s, "Ports", "80/tcp").unwrap().contains("18080"));
        assert!(get(&s, "Mounts", "/data").unwrap().contains("d9s-fx-data"));
        assert_eq!(get(&s, "General", "id").unwrap().len(), 12);
    }

    #[test]
    fn compose_labels_first() {
        let s = summarize(&fixture("inspect-web.json"));
        let labels = &s.sections.iter().find(|(t, _)| t == "Labels").unwrap().1;
        assert!(labels[0].0.starts_with("com.docker.compose."));
        assert!(labels[1].0.starts_with("com.docker.compose."));
        assert_eq!(labels.last().unwrap().0, "org.example.team");
    }

    #[test]
    fn environment_sorted_by_key() {
        let mut insp = fixture("inspect-web.json");
        insp.config.as_mut().unwrap().env = Some(vec![
            "ZED=1".into(),
            "ALPHA=2".into(),
            "MID".into(),
            "BETA=3".into(),
        ]);
        let s = summarize(&insp);
        let env = &s
            .sections
            .iter()
            .find(|(t, _)| t == "Environment")
            .unwrap()
            .1;
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["ALPHA", "BETA", "MID", "ZED"]);
        assert_eq!(get(&s, "Environment", "ALPHA"), Some("2"));
    }

    #[test]
    fn stopped_container_summary_has_exit_code() {
        let s = summarize(&fixture("inspect-exited.json"));
        assert_eq!(get(&s, "State", "status"), Some("exited"));
        assert_eq!(get(&s, "State", "exit code"), Some("3"));
    }

    fn loaded_app() -> App {
        let mut a = App::new(&Config::default());
        a.on_update(StoreUpdate::ReplaceContainers(vec![ContainerRow {
            id: "abc".into(),
            name: "web".into(),
            state: "running".into(),
            ..Default::default()
        }]));
        a.push(Screen::ContainerDetail {
            id: "abc".into(),
            raw: false,
        });
        let insp = fixture("inspect-web.json");
        a.on_msg(AppMsg::Detail(
            DetailKey::Container("abc".into()),
            DetailResult::Loaded {
                summary: summarize(&insp),
                raw: serde_json::to_string_pretty(&insp).unwrap(),
            },
        ));
        a
    }

    #[test]
    fn opening_detail_requests_inspect() {
        let mut a = App::new(&Config::default());
        a.on_update(StoreUpdate::ReplaceContainers(vec![ContainerRow {
            id: "abc".into(),
            name: "web".into(),
            state: "running".into(),
            ..Default::default()
        }]));
        a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            a.take_requests(),
            [
                crate::ui::app::Request::Inspect(DetailKey::Container("abc".into())),
                crate::ui::app::Request::StartEvents {
                    generation: 1,
                    id: "abc".into()
                }
            ]
        );
    }

    #[test]
    fn y_toggles_raw() {
        let mut a = loaded_app();
        let t = crate::ui::testing::render_to_string(&mut a, 100, 20);
        assert!(t.contains("General") && t.contains("d9s-fx-web"), "{t}");
        a.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert_eq!(
            a.screen(),
            &Screen::ContainerDetail {
                id: "abc".into(),
                raw: true
            }
        );
        let t = crate::ui::testing::render_to_string(&mut a, 100, 20);
        assert!(t.contains("\"Id\""), "{t}");
        a.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert_eq!(
            a.screen(),
            &Screen::ContainerDetail {
                id: "abc".into(),
                raw: false
            }
        );
    }

    #[test]
    fn search_moves_to_match() {
        let mut a = loaded_app();
        a.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        for c in "/RestartPolicy".chars() {
            a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            a.text.scroll > 0,
            "scroll={} search={:?} mode={:?} status={:?}",
            a.text.scroll,
            a.text.search,
            a.mode,
            a.status.as_ref().map(|s| &s.text)
        );
        let t = crate::ui::testing::render_to_string(&mut a, 100, 20);
        assert!(t.contains("RestartPolicy"), "{t}");
    }

    #[test]
    fn removed_container_shows_gone() {
        let mut a = loaded_app();
        a.on_update(StoreUpdate::RemoveContainer("abc".into()));
        let t = crate::ui::testing::render_to_string(&mut a, 100, 20);
        assert!(t.contains("container no longer exists"), "{t}");
        a.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(a.nav.len(), 1);
    }
}
