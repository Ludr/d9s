//! Images: one row per tag, dangling images as `<none>`.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Constraint;
use ratatui::style::{Color, Style};

use crate::store::{ImageRow, Kind};
use crate::ui::app::{App, Dialog, DialogAction, Effect, Mode, Screen};
use crate::ui::table::{ListRow, ListSpec};
use crate::ui::views::containers::humanize_age;

/// Decimal units like the docker CLI (1_500_000 → "1.5MB").
pub fn human_size(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut v = bytes.max(0) as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        return format!("{bytes}B");
    }
    let s = format!("{v:.1}");
    format!("{}{}", s.strip_suffix(".0").unwrap_or(&s), UNITS[u])
}

/// "registry:5000/app:v2" → ("registry:5000/app", "v2"). Digest-only refs keep `<none>` tags.
pub fn split_ref(r: &str) -> (String, String) {
    match r.rsplit_once(':') {
        Some((repo, tag)) if !tag.contains('/') => (repo.to_string(), tag.to_string()),
        _ => (r.to_string(), "<none>".to_string()),
    }
}

fn tags(i: &ImageRow) -> Vec<&str> {
    i.repo_tags
        .iter()
        .map(String::as_str)
        .filter(|t| *t != "<none>:<none>")
        .collect()
}

pub fn short_id(id: &str) -> String {
    id.trim_start_matches("sha256:").chars().take(12).collect()
}

/// Row id: the `repo:tag` for tagged rows, the image id for dangling ones.
pub fn spec(app: &App) -> ListSpec {
    let used: HashSet<&str> = app
        .store
        .containers
        .values()
        .map(|c| c.image_id.as_str())
        .collect();
    let mut rows: Vec<(String, String, ListRow)> = Vec::new();
    for i in &app.store.images {
        let in_use = used.contains(i.id.as_str());
        let style = if in_use {
            Style::new()
        } else {
            Style::new().fg(Color::DarkGray)
        };
        let mut push = |id: String, repo: String, tag: String| {
            let cells = vec![
                repo.clone(),
                tag.clone(),
                short_id(&i.id),
                human_size(i.size),
                humanize_age(app.now - i.created),
                if in_use { "yes" } else { "no" }.to_string(),
            ];
            rows.push((repo, tag, ListRow { id, cells, style }));
        };
        let t = tags(i);
        if t.is_empty() {
            push(i.id.clone(), "<none>".into(), "<none>".into());
        }
        for r in t {
            let (repo, tag) = split_ref(r);
            push(r.to_string(), repo, tag);
        }
    }
    // dangling images last
    rows.sort_by(|a, b| (a.0 == "<none>", &a.0, &a.1).cmp(&(b.0 == "<none>", &b.0, &b.1)));
    ListSpec {
        headers: vec!["REPOSITORY", "TAG", "ID", "SIZE", "CREATED", "IN USE"],
        widths: vec![
            Constraint::Fill(3),
            Constraint::Fill(1),
            Constraint::Length(12),
            Constraint::Length(8),
            Constraint::Length(7),
            Constraint::Length(6),
        ],
        rows: rows.into_iter().map(|r| r.2).collect(),
    }
}

/// The image a row id (tag or id) refers to.
fn image_of<'a>(app: &'a App, row_id: &str) -> Option<&'a ImageRow> {
    app.store
        .images
        .iter()
        .find(|i| i.id == row_id || i.repo_tags.iter().any(|t| t == row_id))
}

pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    let row = app.selected_id()?;
    let image = image_of(app, &row)?.clone();
    let tagged = row != image.id;
    match k.code {
        KeyCode::Char('d') if k.modifiers.contains(KeyModifiers::CONTROL) => {
            let what = if tagged {
                format!(
                    "Delete image {row}? (removes this tag; the image goes when no tags are left)"
                )
            } else {
                format!("Delete image {}?", short_id(&image.id))
            };
            app.mode = Mode::Dialog(
                Dialog::confirm(
                    "Delete image",
                    vec![what],
                    DialogAction::RemoveImage { reference: row },
                )
                .with_checkbox("force (also when containers use it)"),
            );
            Some(Effect::None)
        }
        _ if k.modifiers.contains(KeyModifiers::CONTROL) => None,
        KeyCode::Enter => {
            app.push(Screen::Detail {
                kind: Kind::Image,
                id: image.id,
            });
            Some(Effect::None)
        }
        KeyCode::Char('P') => {
            if tagged {
                app.run_pull(row);
            } else {
                app.set_status("cannot pull an untagged image", true);
            }
            Some(Effect::None)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::docker::endpoint::{Endpoint, Source};
    use crate::store::{ContainerRow, ImageRow, StoreUpdate};
    use crate::ui::app::{App, Effect, Mode, Request, Screen, ViewKind};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn img(id: &str, tags: &[&str], size: i64) -> ImageRow {
        ImageRow {
            id: format!("sha256:{id}"),
            repo_tags: tags.iter().map(|s| s.to_string()).collect(),
            size,
            created: 0,
            containers: 0,
        }
    }

    fn images_app() -> App {
        let mut a = App::new(&Config::default());
        a.now = 86_400 * 3;
        a.on_update(StoreUpdate::ReplaceImages(vec![
            img(
                "aaaaaaaaaaaaaaaaaaaa",
                &["nginx:1.27", "nginx:latest"],
                1_500_000,
            ),
            img("bbbbbbbbbbbbbbbbbbbb", &[], 2_000_000_000),
            img(
                "cccccccccccccccccccc",
                &["registry.example.com:5000/team/app:v2"],
                15_300,
            ),
        ]));
        a.on_update(StoreUpdate::ReplaceContainers(vec![ContainerRow {
            id: "c1".into(),
            name: "web".into(),
            image_id: "sha256:aaaaaaaaaaaaaaaaaaaa".into(),
            ..Default::default()
        }]));
        a.goto(ViewKind::Images);
        a
    }

    fn select(a: &mut App, id: &str) {
        let i = a
            .visible_rows(&ViewKind::Images)
            .iter()
            .position(|r| r.id == id)
            .unwrap();
        a.selected.insert(ViewKind::Images, i);
    }

    #[test]
    fn image_rows_one_per_tag() {
        let a = images_app();
        let rows = a.visible_rows(&ViewKind::Images);
        assert_eq!(rows.len(), 4);
        let nginx: Vec<_> = rows
            .iter()
            .filter(|r| r.cells[0] == "nginx")
            .map(|r| r.cells[1].clone())
            .collect();
        assert_eq!(nginx, ["1.27", "latest"]);
        let reg = rows
            .iter()
            .find(|r| r.cells[0] == "registry.example.com:5000/team/app")
            .unwrap();
        assert_eq!(reg.cells[1], "v2");
        assert_eq!(reg.cells[2], "cccccccccccc");
    }

    #[test]
    fn dangling_shows_none() {
        let a = images_app();
        let rows = a.visible_rows(&ViewKind::Images);
        let d = rows.iter().find(|r| r.cells[2] == "bbbbbbbbbbbb").unwrap();
        assert_eq!(
            (d.cells[0].as_str(), d.cells[1].as_str()),
            ("<none>", "<none>")
        );
    }

    #[test]
    fn size_humanized() {
        assert_eq!(human_size(1_500_000), "1.5MB");
        assert_eq!(human_size(2_000_000_000), "2GB");
        assert_eq!(human_size(15_300), "15.3kB");
        assert_eq!(human_size(512), "512B");
    }

    #[test]
    fn in_use_from_containers() {
        let a = images_app();
        let rows = a.visible_rows(&ViewKind::Images);
        assert!(
            rows.iter()
                .filter(|r| r.cells[0] == "nginx")
                .all(|r| r.cells[5] == "yes")
        );
        assert!(
            rows.iter()
                .filter(|r| r.cells[0] != "nginx")
                .all(|r| r.cells[5] == "no")
        );
    }

    #[test]
    fn pull_on_dangling_shows_message() {
        let mut a = images_app();
        select(&mut a, "sha256:bbbbbbbbbbbbbbbbbbbb");
        a.take_requests();
        assert_eq!(a.handle_key(key('P')), Effect::None);
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "cannot pull an untagged image"
        );
        assert!(a.take_requests().is_empty());
    }

    #[test]
    fn pull_tagged_opens_output() {
        let mut a = images_app();
        select(&mut a, "nginx:latest");
        a.take_requests();
        a.handle_key(key('P'));
        let reqs = a.take_requests();
        assert!(
            matches!(&reqs[..], [Request::Pull { image, .. }] if image == "nginx:latest"),
            "{reqs:?}"
        );
        assert!(matches!(a.screen(), Screen::Output(_)));
    }

    #[test]
    fn pull_env_xor() {
        let ep = |ctx: Option<&str>| Endpoint {
            context: ctx.map(String::from),
            host: "unix:///s.sock".into(),
            tls: None,
            skip_tls_verify: false,
            source: Source::PlatformDefault,
        };
        let envs = |c: &tokio::process::Command| -> Vec<(String, Option<String>)> {
            let mut v: Vec<_> = c
                .as_std()
                .get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|v| v.to_string_lossy().into_owned()),
                    )
                })
                .collect();
            v.sort();
            v
        };
        let c = crate::docker::actions::pull_command("nginx:1.27", &ep(Some("colima")));
        assert_eq!(
            envs(&c),
            [
                ("DOCKER_CONTEXT".into(), Some("colima".into())),
                ("DOCKER_HOST".into(), None)
            ]
        );
        let c = crate::docker::actions::pull_command("nginx:1.27", &ep(None));
        assert_eq!(
            envs(&c),
            [
                ("DOCKER_CONTEXT".into(), None),
                ("DOCKER_HOST".into(), Some("unix:///s.sock".into()))
            ]
        );
        let args: Vec<_> = c
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["pull", "nginx:1.27"]);
    }

    #[test]
    fn enter_opens_image_detail_by_id() {
        let mut a = images_app();
        select(&mut a, "nginx:latest");
        a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            a.screen(),
            &Screen::Detail {
                kind: crate::store::Kind::Image,
                id: "sha256:aaaaaaaaaaaaaaaaaaaa".into()
            }
        );
    }

    #[test]
    fn delete_tag_dialog_with_force() {
        let mut a = images_app();
        select(&mut a, "nginx:latest");
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let Mode::Dialog(d) = &a.mode else { panic!() };
        assert_eq!(d.checkboxes.len(), 1);
        assert!(d.body.join(" ").contains("nginx:latest"));
    }

    #[test]
    fn images_view_snapshot() {
        let mut a = images_app();
        insta::assert_snapshot!(crate::ui::testing::render_to_string(&mut a, 110, 8));
    }
}
