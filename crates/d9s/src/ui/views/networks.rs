//! Networks.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Constraint;
use ratatui::style::Style;

use crate::docker::actions::Action;
use crate::store::Kind;
use crate::ui::app::{App, Dialog, DialogAction, Effect, Mode, Screen};
use crate::ui::table::{ListRow, ListSpec};

/// Networks the engine creates itself; Docker refuses to delete them.
pub const BUILTIN: [&str; 3] = ["bridge", "host", "none"];

pub fn spec(app: &App) -> ListSpec {
    let mut nets: Vec<_> = app.store.networks.iter().collect();
    nets.sort_by(|a, b| a.name.cmp(&b.name));
    let rows = nets
        .into_iter()
        .map(|n| ListRow {
            id: n.id.clone(),
            cells: vec![
                n.name.clone(),
                n.driver.clone(),
                n.subnet.clone().unwrap_or_default(),
                n.gateway.clone().unwrap_or_default(),
            ],
            style: Style::new(),
        })
        .collect();
    ListSpec {
        headers: vec!["NAME", "DRIVER", "SUBNET", "GATEWAY"],
        widths: vec![
            Constraint::Fill(2),
            Constraint::Length(8),
            Constraint::Fill(1),
            Constraint::Fill(1),
        ],
        rows,
    }
}

pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    let id = app.selected_id()?;
    let name = app.store.networks.iter().find(|n| n.id == id)?.name.clone();
    match k.code {
        KeyCode::Char('d') if k.modifiers.contains(KeyModifiers::CONTROL) => {
            if BUILTIN.contains(&name.as_str()) {
                app.set_status(
                    format!("{name} is a built-in network and cannot be deleted"),
                    true,
                );
            } else {
                app.mode = Mode::Dialog(Dialog::confirm(
                    "Delete network",
                    vec![format!("Delete network {name}?")],
                    DialogAction::Dispatch(Action::RemoveNetwork { id, name }),
                ));
            }
            Some(Effect::None)
        }
        _ if k.modifiers.contains(KeyModifiers::CONTROL) => None,
        KeyCode::Enter => {
            app.push(Screen::Detail {
                kind: Kind::Network,
                id,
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
    use crate::store::{NetworkRow, StoreUpdate};
    use crate::ui::app::{App, Effect, ViewKind};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn networks_app() -> App {
        let mut a = App::new(&Config::default());
        a.on_update(StoreUpdate::ReplaceNetworks(vec![
            NetworkRow {
                id: "n1".into(),
                name: "bridge".into(),
                driver: "bridge".into(),
                subnet: Some("172.17.0.0/16".into()),
                gateway: Some("172.17.0.1".into()),
            },
            NetworkRow {
                id: "n2".into(),
                name: "host".into(),
                driver: "host".into(),
                subnet: None,
                gateway: None,
            },
            NetworkRow {
                id: "n3".into(),
                name: "shop_default".into(),
                driver: "bridge".into(),
                subnet: Some("172.20.0.0/16".into()),
                gateway: Some("172.20.0.1".into()),
            },
        ]));
        a.goto(ViewKind::Networks);
        a
    }

    #[test]
    fn builtin_networks_cannot_be_deleted() {
        let mut a = networks_app();
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert!(
            a.status.as_ref().unwrap().text.contains("built-in"),
            "{:?}",
            a.status
        );
    }

    #[test]
    fn delete_network_dispatches() {
        let mut a = networks_app();
        a.selected.insert(ViewKind::Networks, 2);
        a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        a.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(
            a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Effect::Dispatch(Action::RemoveNetwork {
                id: "n3".into(),
                name: "shop_default".into()
            })
        );
    }

    #[test]
    fn networks_view_snapshot() {
        let mut a = networks_app();
        insta::assert_snapshot!(crate::ui::testing::render_to_string(&mut a, 90, 8));
    }
}
