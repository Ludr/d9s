use crate::ui::app::ViewKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    View(ViewKind),
    Prune,
}

/// Every name accepted after `:`. `q`/`quit` are deliberately absent: only ctrl+c quits.
const NAMES: &[&str] = &[
    "c",
    "co",
    "compose",
    "containers",
    "context",
    "contexts",
    "ctx",
    "i",
    "images",
    "n",
    "networks",
    "project",
    "projects",
    "prune",
    "v",
    "volumes",
];

pub fn parse_command(s: &str) -> Option<Command> {
    let v = match s.trim() {
        "containers" | "c" | "co" => ViewKind::Containers { project: None },
        "compose" | "project" | "projects" => ViewKind::Compose,
        "images" | "i" => ViewKind::Images,
        "volumes" | "v" => ViewKind::Volumes,
        "networks" | "n" => ViewKind::Networks,
        "ctx" | "context" | "contexts" => ViewKind::Contexts,
        "prune" => return Some(Command::Prune),
        _ => return None,
    };
    Some(Command::View(v))
}

/// Command names starting with `prefix` (aliases of one or two letters omitted unless typed exactly).
pub fn completions(prefix: &str) -> Vec<&'static str> {
    let p = prefix.trim();
    NAMES
        .iter()
        .copied()
        .filter(|n| n.starts_with(p) && (n.len() > 2 || *n == p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::app::ViewKind;

    #[test]
    fn parse_command_aliases() {
        let containers = Some(Command::View(ViewKind::Containers { project: None }));
        for a in ["containers", "c", "co", " co "] {
            assert_eq!(parse_command(a), containers, "{a}");
        }
        for a in ["compose", "project", "projects"] {
            assert_eq!(
                parse_command(a),
                Some(Command::View(ViewKind::Compose)),
                "{a}"
            );
        }
        for (a, k) in [
            ("images", ViewKind::Images),
            ("i", ViewKind::Images),
            ("volumes", ViewKind::Volumes),
            ("v", ViewKind::Volumes),
            ("networks", ViewKind::Networks),
            ("n", ViewKind::Networks),
        ] {
            assert_eq!(parse_command(a), Some(Command::View(k)), "{a}");
        }
        for a in ["ctx", "context", "contexts"] {
            assert_eq!(
                parse_command(a),
                Some(Command::View(ViewKind::Contexts)),
                "{a}"
            );
        }
        assert_eq!(parse_command("prune"), Some(Command::Prune));
        assert_eq!(parse_command("q"), None);
        assert_eq!(parse_command("quit"), None);
        assert_eq!(parse_command("bogus"), None);
    }

    #[test]
    fn completions_by_prefix() {
        assert_eq!(completions("pr"), ["project", "projects", "prune"]);
        assert_eq!(completions("ctx"), ["ctx"]);
    }
}
