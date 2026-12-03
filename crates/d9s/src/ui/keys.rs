//! Key hints per screen, used by the footer and the help view.

use crate::ui::app::{Screen, ViewKind};

pub type Hint = (&'static str, &'static str);

pub const GLOBAL: &[Hint] = &[
    ("←/→", "views"),
    (":", "command"),
    ("/", "filter"),
    ("?", "help"),
    ("esc/q", "back"),
    ("ctrl+c", "quit"),
];

/// Compose keys while bulk mode is on: actions apply to every filtered project.
const COMPOSE_BULK: &[Hint] = &[
    ("ctrl+b", "bulk off"),
    ("enter", "containers"),
    ("l", "logs"),
    ("o", "output"),
    ("u", "up all"),
    ("R", "recreate all"),
    ("d", "down all…"),
    ("D", "down all"),
    ("p", "pull all"),
    ("b", "build all"),
    ("r", "restart all"),
    ("x", "start/stop all"),
    ("ctrl+d", "forget all"),
];

/// Keys specific to a screen (global keys excluded).
pub fn hints(screen: &Screen, bulk_mode: bool) -> Vec<Hint> {
    match screen {
        Screen::List(ViewKind::Compose) if bulk_mode => COMPOSE_BULK.to_vec(),
        Screen::List(ViewKind::Containers { .. }) => vec![
            ("enter", "details"),
            ("l", "logs"),
            ("s", "shell"),
            ("r", "restart"),
            ("x", "start/stop"),
            ("p", "pause"),
            ("ctrl+d", "delete"),
        ],
        Screen::List(ViewKind::Compose) => vec![
            ("enter", "containers"),
            ("l", "logs"),
            ("o", "output"),
            ("u", "up"),
            ("R", "recreate"),
            ("d", "down…"),
            ("D", "down now"),
            ("p", "pull"),
            ("b", "build"),
            ("r", "restart"),
            ("x", "start/stop"),
            ("ctrl+d", "forget"),
            ("ctrl+b", "bulk"),
        ],
        Screen::List(ViewKind::Images) => {
            vec![("enter", "details"), ("P", "pull"), ("ctrl+d", "delete")]
        }
        Screen::List(ViewKind::Volumes) | Screen::List(ViewKind::Networks) => {
            vec![("enter", "details"), ("ctrl+d", "delete")]
        }
        Screen::List(ViewKind::Contexts) => vec![("enter", "switch")],
        Screen::ContainerDetail { .. } => vec![("y", "raw JSON"), ("l", "logs"), ("/", "search")],
        Screen::Logs(_) => vec![
            ("f", "follow"),
            ("t", "timestamps"),
            ("w", "wrap"),
            ("/", "search"),
            ("n/N", "next/prev"),
        ],
        Screen::Detail { .. } | Screen::Output(_) | Screen::Help => vec![],
    }
}
