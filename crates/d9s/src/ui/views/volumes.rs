//! Volumes.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Constraint;
use ratatui::style::{Color, Style};

use crate::store::Kind;
use crate::ui::app::{App, Dialog, DialogAction, Effect, Mode, Screen};
use crate::ui::table::{ListRow, ListSpec};

pub fn spec(app: &App) -> ListSpec {
    let used: HashSet<&str> = app
        .store
        .containers
        .values()
        .flat_map(|c| c.volumes.iter().map(String::as_str))
        .collect();
    let mut vols: Vec<_> = app.store.volumes.iter().collect();
    vols.sort_by(|a, b| a.name.cmp(&b.name));
    let rows = vols
        .into_iter()
        .map(|v| {
            let in_use = used.contains(v.name.as_str());
            ListRow {
                id: v.name.clone(),
                cells: vec![
                    v.name.clone(),
                    v.driver.clone(),
                    v.mountpoint.clone(),
                    if in_use { "yes" } else { "no" }.into(),
                ],
                style: if in_use {
                    Style::new()
                } else {
                    Style::new().fg(Color::DarkGray)
                },
            }
        })
        .collect();
    ListSpec {
        headers: vec!["NAME", "DRIVER", "MOUNTPOINT", "IN USE"],
        widths: vec![
            Constraint::Fill(2),
            Constraint::Length(8),
            Constraint::Fill(3),
            Constraint::Length(6),
        ],
        rows,
    }
}

pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    let name = app.selected_id()?;
    match k.code {
        KeyCode::Char('d') if k.modifiers.contains(KeyModifiers::CONTROL) => {
            app.mode = Mode::Dialog(
                Dialog::confirm(
                    "Delete volume",
                    vec![format!("Delete volume {name}? Its data is lost.")],
                    DialogAction::RemoveVolume { name },
                )
                .with_checkbox("force"),
            );
            Some(Effect::None)
        }
        _ if k.modifiers.contains(KeyModifiers::CONTROL) => None,
        KeyCode::Enter => {
            app.push(Screen::Detail {
                kind: Kind::Volume,
                id: name,
            });
            Some(Effect::None)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::config::Config;
    use crate::docker::actions::Action;
    use crate::store::{ContainerRow, StoreUpdate, VolumeRow};
    use crate::ui::app::{App, Effect, Mode, ViewKind};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn vol(name: &str) -> VolumeRow {
        VolumeRow {
            name: name.into(),
            driver: "local".into(),
            mountpoint: format!("/var/lib/docker/volumes/{name}/_data"),
            ..Default::default()
        }
    }

    fn volumes_app() -> App {
        let mut a = App::new(&Config::default());
        a.on_update(StoreUpdate::ReplaceVolumes(vec![
            vol("shop_db"),
            vol("scratch"),
        ]));
        a.on_update(StoreUpdate::ReplaceContainers(vec![ContainerRow {
            id: "c1".into(),
            volumes: vec!["shop_db".into()],
            ..Default::default()
        }]));
        a.goto(ViewKind::Volumes);
        a
    }

    #[test]
    fn in_use_from_container_mounts() {
        let a = volumes_app();
        let rows = a.visible_rows(&ViewKind::Volumes);
        let get = |n: &str| rows.iter().find(|r| r.id == n).unwrap().cells[3].clone();
        assert_eq!(get("shop_db"), "yes");
        assert_eq!(get("scratch"), "no");
    }

    #[test]
    fn delete_volume_dialog_default_no() {
        let mut a = volumes_app();
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        let Mode::Dialog(d) = &a.mode else {
            panic!("no dialog")
        };
        assert!(!d.focused_yes);
        assert!(d.body.join(" ").contains("scratch"));
        // Enter on the buttons without choosing Yes cancels.
        a.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Effect::None
        );
        assert_eq!(a.mode, Mode::Normal);
        // focus the buttons, pick Yes
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        a.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        a.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(
            a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Effect::Dispatch(Action::RemoveVolume {
                name: "scratch".into(),
                force: false
            })
        );
    }

    #[test]
    fn volumes_view_snapshot() {
        let mut a = volumes_app();
        insta::assert_snapshot!(crate::ui::testing::render_to_string(&mut a, 100, 7));
    }
}
