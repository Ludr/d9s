use std::collections::HashMap;
use std::future::Future;

use anyhow::Result;
use bollard::Docker;
use bollard::models::{ContainerSummary, EventMessageTypeEnum, Network};
use bollard::query_parameters::{
    EventsOptionsBuilder, ListContainersOptionsBuilder, ListImagesOptionsBuilder,
    ListNetworksOptions, ListVolumesOptions,
};
use futures::StreamExt;
use futures::stream::BoxStream;

use crate::store::{ContainerRow, DockerEvent, ImageRow, Kind, NetworkRow, VolumeRow};

/// The Docker operations the watcher needs; faked in tests.
pub trait DockerApi: Clone + Send + Sync + 'static {
    fn list_containers(&self) -> impl Future<Output = Result<Vec<ContainerRow>>> + Send;
    /// `None` if the container no longer exists.
    fn container(&self, id: &str) -> impl Future<Output = Result<Option<ContainerRow>>> + Send;
    fn list_images(&self) -> impl Future<Output = Result<Vec<ImageRow>>> + Send;
    fn list_volumes(&self) -> impl Future<Output = Result<Vec<VolumeRow>>> + Send;
    fn list_networks(&self) -> impl Future<Output = Result<Vec<NetworkRow>>> + Send;
    fn events(&self) -> BoxStream<'static, Result<DockerEvent>>;
}

#[derive(Clone)]
pub struct BollardApi(pub Docker);

impl BollardApi {
    pub(crate) async fn containers(
        &self,
        filters: HashMap<&str, Vec<&str>>,
    ) -> Result<Vec<ContainerRow>> {
        let opts = ListContainersOptionsBuilder::new()
            .all(true)
            .filters(&filters)
            .build();
        Ok(self
            .0
            .list_containers(Some(opts))
            .await?
            .iter()
            .map(container_row)
            .collect())
    }
}

impl DockerApi for BollardApi {
    async fn list_containers(&self) -> Result<Vec<ContainerRow>> {
        self.containers(HashMap::new()).await
    }

    async fn container(&self, id: &str) -> Result<Option<ContainerRow>> {
        Ok(self
            .containers(HashMap::from([("id", vec![id])]))
            .await?
            .into_iter()
            .next())
    }

    async fn list_images(&self) -> Result<Vec<ImageRow>> {
        let opts = ListImagesOptionsBuilder::new().all(false).build();
        Ok(self
            .0
            .list_images(Some(opts))
            .await?
            .into_iter()
            .map(|i| ImageRow {
                id: i.id,
                repo_tags: i.repo_tags,
                size: i.size,
                created: i.created,
                containers: i.containers,
            })
            .collect())
    }

    async fn list_volumes(&self) -> Result<Vec<VolumeRow>> {
        let r = self.0.list_volumes(None::<ListVolumesOptions>).await?;
        Ok(r.volumes
            .unwrap_or_default()
            .into_iter()
            .map(|v| VolumeRow {
                name: v.name,
                driver: v.driver,
                mountpoint: v.mountpoint,
                labels: v.labels.into_iter().collect(),
            })
            .collect())
    }

    async fn list_networks(&self) -> Result<Vec<NetworkRow>> {
        Ok(self
            .0
            .list_networks(None::<ListNetworksOptions>)
            .await?
            .iter()
            .map(network_row)
            .collect())
    }

    fn events(&self) -> BoxStream<'static, Result<DockerEvent>> {
        let filters = HashMap::from([("type", vec!["container", "image", "volume", "network"])]);
        let opts = EventsOptionsBuilder::new().filters(&filters).build();
        self.0
            .events(Some(opts))
            .filter_map(|r| async move {
                match r {
                    Err(e) => Some(Err(e.into())),
                    Ok(m) => {
                        let kind = match m.typ? {
                            EventMessageTypeEnum::CONTAINER => Kind::Container,
                            EventMessageTypeEnum::IMAGE => Kind::Image,
                            EventMessageTypeEnum::VOLUME => Kind::Volume,
                            EventMessageTypeEnum::NETWORK => Kind::Network,
                            _ => return None,
                        };
                        let id = m.actor.and_then(|a| a.id).unwrap_or_default();
                        Some(Ok(DockerEvent {
                            kind,
                            action: m.action.unwrap_or_default(),
                            id,
                        }))
                    }
                }
            })
            .boxed()
    }
}

pub(crate) fn container_row(s: &ContainerSummary) -> ContainerRow {
    let name = s
        .names
        .as_ref()
        .and_then(|n| n.first())
        .map(|n| n.trim_start_matches('/').to_string())
        .unwrap_or_default();
    let mut ports: Vec<String> = s
        .ports
        .iter()
        .flatten()
        .map(|p| {
            let proto = p.typ.map(|t| t.to_string()).unwrap_or_else(|| "tcp".into());
            match p.public_port {
                Some(pub_port) => format!(
                    "{}:{}->{}/{}",
                    p.ip.as_deref().unwrap_or(""),
                    pub_port,
                    p.private_port,
                    proto
                ),
                None => format!("{}/{}", p.private_port, proto),
            }
        })
        .collect();
    ports.dedup();
    ContainerRow {
        id: s.id.clone().unwrap_or_default(),
        name,
        image: s.image.clone().unwrap_or_default(),
        image_id: s.image_id.clone().unwrap_or_default(),
        volumes: s
            .mounts
            .iter()
            .flatten()
            .filter(|m| m.typ == Some(bollard::models::MountPointTypeEnum::VOLUME))
            .filter_map(|m| m.name.clone())
            .collect(),
        networks: s
            .network_settings
            .as_ref()
            .and_then(|n| n.networks.as_ref())
            .map(|n| n.keys().cloned().collect())
            .unwrap_or_default(),
        state: s.state.map(|st| st.to_string()).unwrap_or_default(),
        status: s.status.clone().unwrap_or_default(),
        health: s
            .health
            .as_ref()
            .and_then(|h| h.status)
            .map(|h| h.to_string())
            .filter(|h| !h.is_empty() && h != "none"),
        ports,
        labels: s.labels.clone().unwrap_or_default().into_iter().collect(),
        created: s.created.unwrap_or_default(),
        windows: false,
    }
}

fn network_row(n: &Network) -> NetworkRow {
    let cfg = n
        .ipam
        .as_ref()
        .and_then(|i| i.config.as_ref())
        .and_then(|c| c.first());
    NetworkRow {
        id: n.id.clone().unwrap_or_default(),
        name: n.name.clone().unwrap_or_default(),
        driver: n.driver.clone().unwrap_or_default(),
        subnet: cfg.and_then(|c| c.subnet.clone()),
        gateway: cfg.and_then(|c| c.gateway.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::{ContainerSummary, PortSummary, PortSummaryTypeEnum};
    use std::collections::HashMap;

    #[test]
    fn container_row_maps_summary() {
        let s = ContainerSummary {
            id: Some("abc".into()),
            names: Some(vec!["/web".into()]),
            image: Some("nginx:1.27".into()),
            status: Some("Up 2 hours".into()),
            ports: Some(vec![PortSummary {
                ip: Some("0.0.0.0".into()),
                private_port: 80,
                public_port: Some(8080),
                typ: Some(PortSummaryTypeEnum::TCP),
            }]),
            labels: Some(HashMap::from([(
                "com.docker.compose.project".to_string(),
                "shop".to_string(),
            )])),
            created: Some(42),
            ..Default::default()
        };
        let r = container_row(&s);
        assert_eq!(r.name, "web");
        assert_eq!(r.ports, ["0.0.0.0:8080->80/tcp"]);
        assert_eq!(r.labels["com.docker.compose.project"], "shop");
        assert_eq!(r.created, 42);
    }

    #[test]
    fn unpublished_port_has_no_arrow() {
        let s = ContainerSummary {
            ports: Some(vec![PortSummary {
                ip: None,
                private_port: 5432,
                public_port: None,
                typ: Some(PortSummaryTypeEnum::TCP),
            }]),
            ..Default::default()
        };
        assert_eq!(container_row(&s).ports, ["5432/tcp"]);
    }

    #[tokio::test]
    #[ignore = "needs a running Docker engine"]
    async fn bollard_lists_against_real_engine() {
        use crate::docker::endpoint::{ResolveInput, resolve};
        let args = <crate::cli::Args as clap::Parser>::parse_from(["d9s"]);
        let ep = resolve(&ResolveInput::from_process(&args)).unwrap();
        let api = BollardApi(crate::docker::connect::connect(&ep).unwrap());
        api.list_containers().await.unwrap();
        api.list_images().await.unwrap();
        api.list_volumes().await.unwrap();
        api.list_networks().await.unwrap();
    }
}
