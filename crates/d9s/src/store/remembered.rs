//! Projects d9s has seen, so a project that is down stays visible. Stored in projects.json.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store::compose::{Project, ProjectKey};

const SEP: char = '\u{1f}';

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Remembered {
    /// Keyed by "endpoint\u{1f}name".
    pub projects: BTreeMap<String, RememberedProject>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RememberedProject {
    pub working_dir: PathBuf,
    pub config_files: Vec<PathBuf>,
    pub last_seen: i64,
}

fn key_str(k: &ProjectKey) -> String {
    format!("{}{SEP}{}", k.endpoint, k.name)
}

impl Remembered {
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(t) => serde_json::from_str(&t).unwrap_or_else(|e| {
                tracing::warn!("ignoring corrupt {}: {e}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    /// Atomic write: temp file in the same directory, then rename.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".projects.json.{}.tmp", std::process::id()));
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(&tmp, path)
    }

    /// Record projects that currently have containers. Returns true if anything changed.
    pub fn observe(&mut self, projects: &[Project], now: i64) -> bool {
        let mut changed = false;
        for p in projects.iter().filter(|p| !p.container_ids.is_empty()) {
            let k = key_str(&p.key);
            let differs = self
                .projects
                .get(&k)
                .is_none_or(|r| r.working_dir != p.working_dir || r.config_files != p.config_files);
            if differs {
                self.projects.insert(
                    k,
                    RememberedProject {
                        working_dir: p.working_dir.clone(),
                        config_files: p.config_files.clone(),
                        last_seen: now,
                    },
                );
                changed = true;
            }
        }
        changed
    }

    pub fn forget(&mut self, key: &ProjectKey) {
        self.projects.remove(&key_str(key));
    }

    #[cfg(test)]
    pub fn get(&self, key: &ProjectKey) -> Option<&RememberedProject> {
        self.projects.get(&key_str(key))
    }

    pub fn for_endpoint<'a>(
        &'a self,
        endpoint: &'a str,
    ) -> impl Iterator<Item = (ProjectKey, &'a RememberedProject)> + 'a {
        self.projects.iter().filter_map(move |(k, v)| {
            let (ep, name) = k.split_once(SEP)?;
            (ep == endpoint).then(|| {
                (
                    ProjectKey {
                        endpoint: ep.to_string(),
                        name: name.to_string(),
                    },
                    v,
                )
            })
        })
    }

    /// `$XDG_STATE_HOME/d9s/projects.json`, default `~/.local/state/d9s/projects.json` (also on macOS).
    pub fn default_path() -> PathBuf {
        std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("state")))
            .unwrap_or_default()
            .join("d9s")
            .join("projects.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::compose::{Project, ProjectKey, ProjectStatus};
    use std::collections::BTreeSet;

    fn p(name: &str) -> Project {
        Project {
            key: ProjectKey {
                endpoint: "unix:///x.sock".into(),
                name: name.into(),
            },
            working_dir: format!("/p/{name}").into(),
            config_files: vec![format!("/p/{name}/compose.yaml").into()],
            services: BTreeSet::new(),
            container_ids: vec!["1".into()],
            status: ProjectStatus::Running {
                running: 1,
                total: 1,
            },
        }
    }

    #[test]
    fn observe_then_save_load_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("state/d9s/projects.json");
        let mut r = Remembered::default();
        assert!(r.observe(&[p("shop")], 10));
        assert!(!r.observe(&[p("shop")], 10), "unchanged");
        r.save(&path).unwrap();
        let back = Remembered::load(&path);
        let e = back.get(&p("shop").key).unwrap();
        assert_eq!(e.working_dir, std::path::PathBuf::from("/p/shop"));
        assert_eq!(e.last_seen, 10);
    }

    #[test]
    fn corrupt_file_loads_default() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("projects.json");
        std::fs::write(&path, "{not json").unwrap();
        assert!(Remembered::load(&path).projects.is_empty());
        assert!(
            Remembered::load(&d.path().join("missing.json"))
                .projects
                .is_empty()
        );
    }

    #[test]
    fn forget_removes() {
        let mut r = Remembered::default();
        r.observe(&[p("shop"), p("blog")], 1);
        r.forget(&p("shop").key);
        assert!(r.get(&p("shop").key).is_none());
        assert!(r.get(&p("blog").key).is_some());
    }

    #[test]
    fn down_projects_are_not_reobserved_as_changes() {
        let mut r = Remembered::default();
        r.observe(&[p("shop")], 1);
        let mut down = p("shop");
        down.status = ProjectStatus::Down;
        down.container_ids.clear();
        assert!(
            !r.observe(&[down], 99),
            "a remembered-only project must not refresh last_seen"
        );
    }
}
