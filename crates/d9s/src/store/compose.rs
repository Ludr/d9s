//! Compose projects derived from container labels, merged with remembered projects.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::store::ContainerRow;
use crate::store::remembered::Remembered;

pub const L_PROJECT: &str = "com.docker.compose.project";
pub const L_SERVICE: &str = "com.docker.compose.service";
pub const L_WORKDIR: &str = "com.docker.compose.project.working_dir";
pub const L_FILES: &str = "com.docker.compose.project.config_files";
pub const L_ONEOFF: &str = "com.docker.compose.oneoff";

/// A project belongs to one engine: (endpoint host, project name).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProjectKey {
    pub endpoint: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ProjectStatus {
    Running { running: usize, total: usize },
    Down,
    ComposeFileMissing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub key: ProjectKey,
    pub working_dir: PathBuf,
    pub config_files: Vec<PathBuf>,
    pub services: BTreeSet<String>,
    pub container_ids: Vec<String>,
    pub status: ProjectStatus,
}

impl Project {
    /// Project selection for `d9s-compose`; the caller adds the engine (context or host).
    pub fn target(&self) -> d9s_compose::Target {
        let mut t = d9s_compose::Target::new().project_name(&self.key.name);
        for f in &self.config_files {
            t = t.file(f);
        }
        if !self.working_dir.as_os_str().is_empty() {
            t = t.project_directory(&self.working_dir);
        }
        t
    }
}

pub fn derive_projects(
    endpoint: &str,
    containers: &IndexMap<String, ContainerRow>,
    remembered: &Remembered,
    file_exists: impl Fn(&Path) -> bool,
) -> Vec<Project> {
    let mut by_name: BTreeMap<String, Project> = BTreeMap::new();
    let mut running: BTreeMap<String, usize> = BTreeMap::new();
    for c in containers.values() {
        let Some(name) = c.labels.get(L_PROJECT) else {
            continue;
        };
        let p = by_name.entry(name.clone()).or_insert_with(|| Project {
            key: ProjectKey {
                endpoint: endpoint.to_string(),
                name: name.clone(),
            },
            working_dir: c
                .labels
                .get(L_WORKDIR)
                .map(PathBuf::from)
                .unwrap_or_default(),
            config_files: c
                .labels
                .get(L_FILES)
                .map(|f| {
                    f.split(',')
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default(),
            services: BTreeSet::new(),
            container_ids: vec![],
            status: ProjectStatus::Down,
        });
        p.container_ids.push(c.id.clone());
        let oneoff = c
            .labels
            .get(L_ONEOFF)
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
        if !oneoff {
            if let Some(s) = c.labels.get(L_SERVICE) {
                p.services.insert(s.clone());
            }
        }
        if c.state == "running" {
            *running.entry(name.clone()).or_default() += 1;
        }
    }
    for p in by_name.values_mut() {
        p.status = ProjectStatus::Running {
            running: running.get(&p.key.name).copied().unwrap_or(0),
            total: p.container_ids.len(),
        };
    }
    for (key, r) in remembered.for_endpoint(endpoint) {
        if by_name.contains_key(&key.name) {
            continue;
        }
        let missing = !r.config_files.is_empty() && !r.config_files.iter().any(|f| file_exists(f));
        by_name.insert(
            key.name.clone(),
            Project {
                working_dir: r.working_dir.clone(),
                config_files: r.config_files.clone(),
                services: BTreeSet::new(),
                container_ids: vec![],
                status: if missing {
                    ProjectStatus::ComposeFileMissing
                } else {
                    ProjectStatus::Down
                },
                key,
            },
        );
    }
    by_name.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ContainerRow;
    use std::path::PathBuf;

    const EP: &str = "unix:///colima.sock";

    fn c(id: &str, project: &str, service: &str, state: &str, files: &str) -> ContainerRow {
        let mut labels = BTreeMap::new();
        labels.insert(L_PROJECT.into(), project.into());
        labels.insert(L_SERVICE.into(), service.into());
        labels.insert(L_WORKDIR.into(), format!("/p/{project}"));
        labels.insert(L_FILES.into(), files.into());
        ContainerRow {
            id: id.into(),
            name: id.into(),
            state: state.into(),
            labels,
            ..Default::default()
        }
    }

    fn map(v: Vec<ContainerRow>) -> IndexMap<String, ContainerRow> {
        v.into_iter().map(|c| (c.id.clone(), c)).collect()
    }

    fn all_exist(_: &Path) -> bool {
        true
    }

    #[test]
    fn groups_by_project_label() {
        let cs = map(vec![
            c("1", "shop", "web", "running", "/p/shop/compose.yaml"),
            c("2", "shop", "db", "exited", "/p/shop/compose.yaml"),
            c("3", "blog", "web", "running", "/p/blog/compose.yaml"),
            ContainerRow {
                id: "4".into(),
                ..Default::default()
            },
        ]);
        let ps = derive_projects(EP, &cs, &Remembered::default(), all_exist);
        assert_eq!(
            ps.iter().map(|p| p.key.name.as_str()).collect::<Vec<_>>(),
            ["blog", "shop"]
        );
        let shop = &ps[1];
        assert_eq!(
            shop.status,
            ProjectStatus::Running {
                running: 1,
                total: 2
            }
        );
        assert_eq!(shop.services.iter().collect::<Vec<_>>(), ["db", "web"]);
        assert_eq!(shop.working_dir, PathBuf::from("/p/shop"));
        assert_eq!(shop.key.endpoint, EP);
    }

    #[test]
    fn oneoff_not_a_service() {
        let mut one = c("2", "shop", "migrate", "exited", "/p/shop/compose.yaml");
        one.labels.insert(L_ONEOFF.into(), "True".into());
        let cs = map(vec![
            c("1", "shop", "web", "running", "/p/shop/compose.yaml"),
            one,
        ]);
        let p = &derive_projects(EP, &cs, &Remembered::default(), all_exist)[0];
        assert_eq!(p.services.len(), 1);
        assert_eq!(p.container_ids.len(), 2);
    }

    #[test]
    fn config_files_split_on_comma() {
        let cs = map(vec![c(
            "1",
            "shop",
            "web",
            "running",
            "/my proj/compose.yaml,/my proj/compose.override.yaml",
        )]);
        let p = &derive_projects(EP, &cs, &Remembered::default(), all_exist)[0];
        assert_eq!(
            p.config_files,
            [
                PathBuf::from("/my proj/compose.yaml"),
                PathBuf::from("/my proj/compose.override.yaml")
            ]
        );
    }

    fn remembered_shop() -> Remembered {
        let mut r = Remembered::default();
        let p = Project {
            key: ProjectKey {
                endpoint: EP.into(),
                name: "shop".into(),
            },
            working_dir: "/old".into(),
            config_files: vec!["/old/compose.yaml".into()],
            services: BTreeSet::new(),
            container_ids: vec!["old".into()],
            status: ProjectStatus::Running {
                running: 1,
                total: 1,
            },
        };
        assert!(r.observe(&[p], 1));
        r
    }

    #[test]
    fn remembered_without_containers_is_down() {
        let ps = derive_projects(EP, &IndexMap::new(), &remembered_shop(), all_exist);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].status, ProjectStatus::Down);
        assert_eq!(ps[0].config_files, [PathBuf::from("/old/compose.yaml")]);
    }

    #[test]
    fn remembered_for_other_endpoint_hidden() {
        let ps = derive_projects(
            "unix:///other.sock",
            &IndexMap::new(),
            &remembered_shop(),
            all_exist,
        );
        assert!(ps.is_empty());
    }

    #[test]
    fn missing_file_status() {
        let ps = derive_projects(EP, &IndexMap::new(), &remembered_shop(), |_| false);
        assert_eq!(ps[0].status, ProjectStatus::ComposeFileMissing);
    }

    #[test]
    fn labels_override_remembered_paths() {
        let cs = map(vec![c(
            "1",
            "shop",
            "web",
            "running",
            "/p/shop/compose.yaml",
        )]);
        let ps = derive_projects(EP, &cs, &remembered_shop(), all_exist);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].working_dir, PathBuf::from("/p/shop"));
    }

    #[test]
    fn project_target_args() {
        let cs = map(vec![c(
            "1",
            "shop",
            "web",
            "running",
            "/p/shop/a.yaml,/p/shop/b.yaml",
        )]);
        let p = &derive_projects(EP, &cs, &Remembered::default(), all_exist)[0];
        let args: Vec<String> = p
            .target()
            .global_args()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "-p",
                "shop",
                "-f",
                "/p/shop/a.yaml",
                "-f",
                "/p/shop/b.yaml",
                "--project-directory",
                "/p/shop"
            ]
        );
    }
}
