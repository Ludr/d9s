//! `:prune`: a preview of what would be removed, with opt-in volumes and tagged images.

use std::collections::HashSet;

use crate::docker::actions::Action;
pub use crate::docker::actions::PruneOptions;
pub use crate::docker::df::DiskUsage;
use crate::store::Store;
use crate::ui::app::{Dialog, DialogAction};
use crate::ui::views::images::human_size;
use crate::ui::views::networks::BUILTIN;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrunePreview {
    pub stopped_containers: usize,
    pub unused_networks: usize,
    /// (count, bytes)
    pub images: (usize, u64),
    /// (count, bytes); (0, 0) unless volumes are opted in.
    pub volumes: (usize, u64),
    pub build_cache: u64,
}

fn kept_state(s: &str) -> bool {
    matches!(s, "running" | "paused" | "restarting")
}

/// What `prune` would remove. Containers go first, so anything used only by stopped
/// containers counts as unused. Sizes come from `df` when available.
pub fn compute_preview(store: &Store, df: Option<&DiskUsage>, o: &PruneOptions) -> PrunePreview {
    let kept: Vec<_> = store
        .containers
        .values()
        .filter(|c| kept_state(&c.state))
        .collect();
    let used_images: HashSet<&str> = kept.iter().map(|c| c.image_id.as_str()).collect();
    let used_nets: HashSet<&str> = kept
        .iter()
        .flat_map(|c| c.networks.iter().map(String::as_str))
        .collect();
    let used_vols: HashSet<&str> = kept
        .iter()
        .flat_map(|c| c.volumes.iter().map(String::as_str))
        .collect();

    let image_bytes = |id: &str, fallback: i64| -> u64 {
        let b = df
            .and_then(|d| d.images.iter().find(|i| i.id == id))
            .map(|i| i.size - i.shared_size.max(0))
            .unwrap_or(fallback);
        b.max(0) as u64
    };
    let images = store
        .images
        .iter()
        .filter(|i| !used_images.contains(i.id.as_str()))
        .filter(|i| o.all_images || i.repo_tags.iter().all(|t| t == "<none>:<none>"))
        .fold((0, 0), |(n, b), i| (n + 1, b + image_bytes(&i.id, i.size)));

    let volumes = if o.volumes {
        store
            .volumes
            .iter()
            .filter(|v| !used_vols.contains(v.name.as_str()))
            .fold((0, 0), |(n, b), v| {
                let size = df
                    .and_then(|d| d.volumes.iter().find(|x| x.name == v.name))
                    .and_then(|x| x.usage_data.as_ref())
                    .map(|u| u.size.max(0) as u64)
                    .unwrap_or(0);
                (n + 1, b + size)
            })
    } else {
        (0, 0)
    };

    PrunePreview {
        stopped_containers: store.containers.len() - kept.len(),
        unused_networks: store
            .networks
            .iter()
            .filter(|n| !BUILTIN.contains(&n.name.as_str()) && !used_nets.contains(n.name.as_str()))
            .count(),
        images,
        volumes,
        build_cache: df
            .map(|d| {
                d.build_cache
                    .iter()
                    .filter(|b| !b.in_use && !b.shared)
                    .map(|b| b.size.max(0) as u64)
                    .sum()
            })
            .unwrap_or(0),
    }
}

fn body(p: &PrunePreview, o: &PruneOptions, sizes: bool) -> Vec<String> {
    let size = |b: u64| {
        if sizes {
            format!(" ({})", human_size(b as i64))
        } else {
            String::new()
        }
    };
    let mut out = vec![
        format!("stopped containers: {}", p.stopped_containers),
        format!("unused networks: {}", p.unused_networks),
        format!(
            "{}: {}{}",
            if o.all_images {
                "unused images"
            } else {
                "dangling images"
            },
            p.images.0,
            size(p.images.1)
        ),
        if o.volumes {
            format!("volumes: {}{}", p.volumes.0, size(p.volumes.1))
        } else {
            "volumes: kept".to_string()
        },
    ];
    if sizes {
        out.push(format!("build cache: {}", human_size(p.build_cache as i64)));
        let total = p.images.1 + p.volumes.1 + p.build_cache;
        out.push(String::new());
        out.push(format!("frees about {}", human_size(total as i64)));
    } else {
        out.push("build cache: unused entries".into());
        out.push(String::new());
        out.push("(sizes unavailable for this endpoint)".into());
    }
    out
}

fn options(d: &Dialog) -> PruneOptions {
    PruneOptions {
        all_images: d.checked(0),
        volumes: d.checked(1),
    }
}

pub fn dialog(store: &Store, df: Option<DiskUsage>) -> Dialog {
    let mut d = Dialog::confirm("Prune", vec![], DialogAction::Prune(Box::new(df)))
        .list_body()
        .with_checkbox("all unused images (-a)")
        .with_checkbox("unused volumes, including named");
    refresh(store, &mut d);
    d
}

/// Recompute the preview after a checkbox changes.
pub fn refresh(store: &Store, d: &mut Dialog) {
    let DialogAction::Prune(df) = &d.on_confirm else {
        return;
    };
    let o = options(d);
    let p = compute_preview(store, df.as_ref().as_ref(), &o);
    d.body = body(&p, &o, df.is_some());
}

pub fn confirm(d: &Dialog) -> Action {
    Action::Prune(options(d))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::docker::actions::{Action, PruneStep, prune_plan};
    use crate::store::{ContainerRow, ImageRow, NetworkRow, StoreUpdate, VolumeRow};
    use crate::ui::app::{App, AppMsg, Effect, Mode, Request};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    const DF: &str = r#"{
        "LayersSize": 1,
        "Images": [
            {"Id": "sha256:used", "Size": 100000000, "SharedSize": 20000000, "Containers": 1},
            {"Id": "sha256:dangling", "Size": 5000000, "SharedSize": 0, "Containers": 0},
            {"Id": "sha256:tagged", "Size": 30000000, "SharedSize": -1, "Containers": 0}
        ],
        "Volumes": [
            {"Name": "db", "UsageData": {"Size": 7000000, "RefCount": 1}},
            {"Name": "old", "UsageData": {"Size": 2000000, "RefCount": 0}},
            {"Name": "fromstopped", "UsageData": {"Size": 1000000, "RefCount": 1}}
        ],
        "BuildCache": [
            {"ID": "a", "Size": 4000000, "InUse": false, "Shared": false},
            {"ID": "b", "Size": 9000000, "InUse": true, "Shared": false},
            {"ID": "c", "Size": 1000000, "InUse": false, "Shared": true}
        ],
        "ImageUsage": {"TotalCount": 3}
    }"#;

    fn c(id: &str, state: &str, image_id: &str, vols: &[&str], nets: &[&str]) -> ContainerRow {
        ContainerRow {
            id: id.into(),
            name: id.into(),
            state: state.into(),
            image_id: image_id.into(),
            volumes: vols.iter().map(|s| s.to_string()).collect(),
            networks: nets.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn store_app() -> App {
        let mut a = App::new(&Config::default());
        a.on_update(StoreUpdate::ReplaceContainers(vec![
            c("run", "running", "sha256:used", &["db"], &["shop_default"]),
            c(
                "stopped",
                "exited",
                "sha256:tagged",
                &["fromstopped"],
                &["oldnet"],
            ),
            c("created", "created", "sha256:used", &[], &[]),
        ]));
        let img = |id: &str, tags: &[&str], size| ImageRow {
            id: id.into(),
            repo_tags: tags.iter().map(|s| s.to_string()).collect(),
            size,
            ..Default::default()
        };
        a.on_update(StoreUpdate::ReplaceImages(vec![
            img("sha256:used", &["app:1"], 100_000_000),
            img("sha256:dangling", &[], 5_000_000),
            img("sha256:tagged", &["old:1"], 30_000_000),
        ]));
        let vol = |n: &str| VolumeRow {
            name: n.into(),
            ..Default::default()
        };
        a.on_update(StoreUpdate::ReplaceVolumes(vec![
            vol("db"),
            vol("old"),
            vol("fromstopped"),
        ]));
        let net = |n: &str| NetworkRow {
            id: n.into(),
            name: n.into(),
            ..Default::default()
        };
        a.on_update(StoreUpdate::ReplaceNetworks(vec![
            net("bridge"),
            net("host"),
            net("none"),
            net("shop_default"),
            net("oldnet"),
            net("empty"),
        ]));
        a
    }

    fn df() -> DiskUsage {
        serde_json::from_str(DF).unwrap()
    }

    #[test]
    fn parses_legacy_df_lists() {
        let d = df();
        assert_eq!(d.images.len(), 3);
        assert_eq!(d.volumes[1].usage_data.as_ref().unwrap().size, 2_000_000);
        assert_eq!(d.build_cache.len(), 3);
        let empty: DiskUsage = serde_json::from_str(r#"{"ImageUsage": {}}"#).unwrap();
        assert!(empty.images.is_empty());
    }

    #[test]
    fn preview_defaults_exclude_volumes_and_tagged_images() {
        let a = store_app();
        let p = compute_preview(&a.store, Some(&df()), &PruneOptions::default());
        assert_eq!(p.stopped_containers, 2);
        assert_eq!(
            p.unused_networks, 2,
            "oldnet (only on a stopped container) and empty"
        );
        assert_eq!(p.images, (1, 5_000_000), "dangling only");
        assert_eq!(p.volumes, (0, 0));
        assert_eq!(p.build_cache, 4_000_000);
    }

    #[test]
    fn preview_with_all_images_counts_unused_tagged() {
        let a = store_app();
        let o = PruneOptions {
            all_images: true,
            volumes: true,
        };
        let p = compute_preview(&a.store, Some(&df()), &o);
        assert_eq!(
            p.images,
            (2, 35_000_000),
            "dangling + tagged; the running container's image stays"
        );
        assert_eq!(
            p.volumes,
            (2, 3_000_000),
            "old + the stopped container's volume; db stays"
        );
    }

    #[test]
    fn preview_without_df_counts_from_store() {
        let a = store_app();
        let p = compute_preview(
            &a.store,
            None,
            &PruneOptions {
                all_images: true,
                volumes: true,
            },
        );
        assert_eq!(p.images, (2, 35_000_000));
        assert_eq!(p.volumes, (2, 0));
        assert_eq!(p.build_cache, 0);
    }

    #[test]
    fn prune_dialog_defaults_no_and_boxes_off() {
        let mut a = store_app();
        a.take_requests();
        a.handle_key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE));
        for ch in "prune\r".chars() {
            let code = if ch == '\r' {
                KeyCode::Enter
            } else {
                KeyCode::Char(ch)
            };
            a.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        assert!(a.take_requests().contains(&Request::LoadDiskUsage));
        a.on_msg(AppMsg::DiskUsage(Some(df())));
        let Mode::Dialog(d) = &a.mode else {
            panic!("{:?}", a.mode)
        };
        assert!(!d.focused_yes);
        assert_eq!(
            d.checkboxes,
            vec![
                ("all unused images (-a)".to_string(), false),
                ("unused volumes, including named".to_string(), false)
            ]
        );
        let body = d.body.join("\n");
        assert!(body.contains("stopped containers: 2"), "{body}");
        assert!(body.contains("volumes: kept"), "{body}");
        // toggling the volumes box recomputes the preview
        a.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE)); // Cancel → volumes box
        a.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        let Mode::Dialog(d) = &a.mode else { panic!() };
        assert!(
            d.body.join("\n").contains("volumes: 2 (3MB)"),
            "{:?}",
            d.body
        );
        // confirm
        a.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        a.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(
            a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Effect::Dispatch(Action::Prune(PruneOptions {
                all_images: false,
                volumes: true
            }))
        );
    }

    #[test]
    fn prune_calls_volume_prune_only_when_checked() {
        assert_eq!(
            prune_plan(&PruneOptions::default()),
            vec![
                PruneStep::Containers,
                PruneStep::Networks,
                PruneStep::Images {
                    dangling_only: true
                },
                PruneStep::BuildCache
            ]
        );
        assert_eq!(
            prune_plan(&PruneOptions {
                all_images: true,
                volumes: true
            }),
            vec![
                PruneStep::Containers,
                PruneStep::Networks,
                PruneStep::Images {
                    dangling_only: false
                },
                PruneStep::BuildCache,
                PruneStep::Volumes
            ]
        );
    }
}
