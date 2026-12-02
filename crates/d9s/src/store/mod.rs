use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ContainerRow {
    pub id: String,
    pub name: String,
    pub image: String,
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
