pub mod compose;
pub mod remembered;

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ContainerRow {
    pub id: String,
    pub name: String,
    pub image: String,
    /// `sha256:…` id of the image, for the images view's IN USE.
    pub image_id: String,
    /// Names of named volumes mounted, for the volumes view's IN USE.
    pub volumes: Vec<String>,
    /// Names of the networks it is attached to.
    pub networks: Vec<String>,
    pub state: String,
    pub status: String,
    pub health: Option<String>,
    pub ports: Vec<String>,
    pub labels: BTreeMap<String, String>,
    pub created: i64,
    pub windows: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImageRow {
    pub id: String,
    pub repo_tags: Vec<String>,
    pub size: i64,
    pub created: i64,
    pub containers: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct VolumeRow {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NetworkRow {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub subnet: Option<String>,
    pub gateway: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Container,
    Image,
    Volume,
    Network,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DockerEvent {
    pub kind: Kind,
    pub action: String,
    pub id: String,
}

use std::collections::HashMap;

use indexmap::IndexMap;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum ConnState {
    #[default]
    Connecting,
    Connected,
    Disconnected {
        error: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatsSample {
    pub cpu_percent: f64,
    pub mem_bytes: u64,
    pub mem_limit: u64,
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // short-lived channel messages; boxing buys nothing
pub enum StoreUpdate {
    ReplaceContainers(Vec<ContainerRow>),
    UpsertContainer(ContainerRow),
    RemoveContainer(String),
    ReplaceImages(Vec<ImageRow>),
    ReplaceVolumes(Vec<VolumeRow>),
    ReplaceNetworks(Vec<NetworkRow>),
    Stats(String, StatsSample),
    /// The stats stream for this container ended; its last sample is no longer live.
    StatsGone(String),
    Conn(ConnState),
    Clear,
}

/// Everything the UI renders from. Only the UI loop mutates it, via [`Store::apply`].
#[derive(Default, Debug)]
pub struct Store {
    /// Keyed by container id, kept sorted by name.
    pub containers: IndexMap<String, ContainerRow>,
    pub images: Vec<ImageRow>,
    pub volumes: Vec<VolumeRow>,
    pub networks: Vec<NetworkRow>,
    pub stats: HashMap<String, StatsSample>,
    pub conn: ConnState,
    /// Bumped on every change, so views can cache derived data.
    pub generation: u64,
}

impl Store {
    pub fn apply(&mut self, u: StoreUpdate) {
        match u {
            StoreUpdate::ReplaceContainers(v) => {
                self.containers = v.into_iter().map(|c| (c.id.clone(), c)).collect();
                self.stats.retain(|id, _| self.containers.contains_key(id));
                self.sort_containers();
            }
            StoreUpdate::UpsertContainer(c) => {
                let resort = self
                    .containers
                    .get(&c.id)
                    .is_none_or(|old| old.name != c.name);
                self.containers.insert(c.id.clone(), c);
                if resort {
                    self.sort_containers();
                }
            }
            StoreUpdate::RemoveContainer(id) => {
                self.containers.shift_remove(&id);
                self.stats.remove(&id);
            }
            StoreUpdate::ReplaceImages(v) => self.images = v,
            StoreUpdate::ReplaceVolumes(v) => self.volumes = v,
            StoreUpdate::ReplaceNetworks(v) => self.networks = v,
            StoreUpdate::Stats(id, s) => {
                if self.containers.contains_key(&id) {
                    self.stats.insert(id, s);
                }
            }
            StoreUpdate::StatsGone(id) => {
                self.stats.remove(&id);
            }
            StoreUpdate::Conn(c) => self.conn = c,
            StoreUpdate::Clear => {
                let generation = self.generation;
                *self = Store {
                    generation,
                    ..Default::default()
                };
            }
        }
        self.generation += 1;
    }

    fn sort_containers(&mut self) {
        self.containers
            .sort_by(|_, a, _, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, name: &str, state: &str) -> ContainerRow {
        ContainerRow {
            id: id.into(),
            name: name.into(),
            state: state.into(),
            ..Default::default()
        }
    }

    fn sample() -> StatsSample {
        StatsSample {
            cpu_percent: 1.0,
            mem_bytes: 2,
            mem_limit: 3,
        }
    }

    #[test]
    fn stats_gone_removes_the_sample() {
        let mut s = Store::default();
        s.apply(StoreUpdate::ReplaceContainers(vec![c("1", "a", "running")]));
        s.apply(StoreUpdate::Stats("1".into(), sample()));
        s.apply(StoreUpdate::StatsGone("1".into()));
        assert!(s.stats.is_empty());
    }

    #[test]
    fn replace_then_upsert_updates_one_row() {
        let mut s = Store::default();
        s.apply(StoreUpdate::ReplaceContainers(vec![
            c("1", "b", "running"),
            c("2", "a", "running"),
        ]));
        s.apply(StoreUpdate::UpsertContainer(c("1", "b", "exited")));
        assert_eq!(s.containers.len(), 2);
        assert_eq!(s.containers["1"].state, "exited");
        assert_eq!(s.containers["2"].state, "running");
        // sorted by name for display
        assert_eq!(
            s.containers
                .values()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
    }

    #[test]
    fn remove_drops_row_and_stats() {
        let mut s = Store::default();
        s.apply(StoreUpdate::ReplaceContainers(vec![c("1", "a", "running")]));
        s.apply(StoreUpdate::Stats("1".into(), sample()));
        s.apply(StoreUpdate::RemoveContainer("1".into()));
        assert!(s.containers.is_empty() && s.stats.is_empty());
    }

    #[test]
    fn upsert_unknown_inserts() {
        let mut s = Store::default();
        s.apply(StoreUpdate::UpsertContainer(c("9", "z", "created")));
        assert!(s.containers.contains_key("9"));
    }

    #[test]
    fn replace_containers_drops_stale_stats() {
        let mut s = Store::default();
        s.apply(StoreUpdate::Stats("gone".into(), sample()));
        s.apply(StoreUpdate::ReplaceContainers(vec![c("1", "a", "running")]));
        assert!(s.stats.is_empty());
    }

    #[test]
    fn generation_increments() {
        let mut s = Store::default();
        let g = s.generation;
        s.apply(StoreUpdate::ReplaceVolumes(vec![]));
        s.apply(StoreUpdate::Conn(ConnState::Connected));
        assert_eq!(s.generation, g + 2);
    }

    #[test]
    fn clear_resets_everything_and_sets_connecting() {
        let mut s = Store::default();
        s.apply(StoreUpdate::ReplaceContainers(vec![c("1", "a", "running")]));
        s.apply(StoreUpdate::ReplaceImages(vec![ImageRow::default()]));
        s.apply(StoreUpdate::Conn(ConnState::Connected));
        s.apply(StoreUpdate::Clear);
        assert!(s.containers.is_empty() && s.images.is_empty());
        assert_eq!(s.conn, ConnState::Connecting);
    }
}
