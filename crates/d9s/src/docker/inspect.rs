//! Loads detail screens: inspect + summary for containers, images, volumes and networks.

use std::collections::HashMap;

use bollard::Docker;
use bollard::errors::Error as BErr;
use bollard::query_parameters::{
    InspectContainerOptions, InspectNetworkOptions, ListContainersOptionsBuilder,
};

use crate::ui::app::{DetailKey, DetailResult};
use crate::ui::views::container_detail::{Summary, summarize};
use crate::ui::views::containers::{human_bytes, humanize_age};

fn not_found(e: &BErr) -> bool {
    matches!(
        e,
        BErr::DockerResponseServerError {
            status_code: 404,
            ..
        }
    )
}

fn pretty<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

pub async fn load(docker: &Docker, key: &DetailKey) -> DetailResult {
    let r = match key {
        DetailKey::Container(id) => match docker
            .inspect_container(id, None::<InspectContainerOptions>)
            .await
        {
            Ok(c) => Ok(DetailResult::Loaded {
                summary: summarize(&c),
                raw: pretty(&c),
            }),
            Err(e) => Err(e),
        },
        DetailKey::Image(id) => image(docker, id).await,
        DetailKey::Volume(name) => volume(docker, name).await,
        DetailKey::Network(id) => network(docker, id).await,
    };
    match r {
        Ok(d) => d,
        Err(e) if not_found(&e) => DetailResult::Gone,
        Err(e) => DetailResult::Failed(e.to_string()),
    }
}

async fn users(docker: &Docker, filter: &str, value: &str) -> Vec<(String, String)> {
    let f = HashMap::from([(filter, vec![value])]);
    let opts = ListContainersOptionsBuilder::new()
        .all(true)
        .filters(&f)
        .build();
    docker
        .list_containers(Some(opts))
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let name = c
                .names
                .and_then(|n| n.into_iter().next())
                .unwrap_or_default();
            (
                name.trim_start_matches('/').to_string(),
                c.state.map(|s| s.to_string()).unwrap_or_default(),
            )
        })
        .collect()
}

async fn image(docker: &Docker, id: &str) -> Result<DetailResult, BErr> {
    let i = docker.inspect_image(id).await?;
    let hist = docker.image_history(id).await.unwrap_or_default();
    let mut s = Summary::default();
    let now = crate::ui::app::unix_now();
    s.section(
        "General",
        vec![
            (
                "id".into(),
                i.id.clone()
                    .unwrap_or_default()
                    .trim_start_matches("sha256:")
                    .chars()
                    .take(12)
                    .collect(),
            ),
            (
                "tags".into(),
                i.repo_tags.clone().unwrap_or_default().join(", "),
            ),
            (
                "size".into(),
                human_bytes(i.size.unwrap_or_default().max(0) as u64),
            ),
            ("created".into(), i.created.clone().unwrap_or_default()),
            (
                "platform".into(),
                format!(
                    "{}/{}",
                    i.os.clone().unwrap_or_default(),
                    i.architecture.clone().unwrap_or_default()
                ),
            ),
        ],
    );
    s.section(
        "Layers",
        hist.iter()
            .map(|h| {
                let by = h
                    .created_by
                    .trim_start_matches("/bin/sh -c ")
                    .trim_start_matches("#(nop) ")
                    .to_string();
                (
                    format!(
                        "{:>9} {:>4}",
                        human_bytes(h.size.max(0) as u64),
                        humanize_age(now - h.created)
                    ),
                    by,
                )
            })
            .collect(),
    );
    s.section("Used by", users(docker, "ancestor", id).await);
    Ok(DetailResult::Loaded {
        summary: s,
        raw: pretty(&i),
    })
}

async fn volume(docker: &Docker, name: &str) -> Result<DetailResult, BErr> {
    let v = docker.inspect_volume(name).await?;
    let mut s = Summary::default();
    s.section(
        "General",
        vec![
            ("name".into(), v.name.clone()),
            ("driver".into(), v.driver.clone()),
            ("mountpoint".into(), v.mountpoint.clone()),
            ("created".into(), v.created_at.clone().unwrap_or_default()),
        ],
    );
    let mut labels: Vec<(String, String)> = v.labels.clone().into_iter().collect();
    labels.sort();
    s.section("Labels", labels);
    s.section("Used by", users(docker, "volume", name).await);
    Ok(DetailResult::Loaded {
        summary: s,
        raw: pretty(&v),
    })
}

async fn network(docker: &Docker, id: &str) -> Result<DetailResult, BErr> {
    let n = docker
        .inspect_network(id, None::<InspectNetworkOptions>)
        .await?;
    let cfg = n
        .ipam
        .as_ref()
        .and_then(|i| i.config.as_ref())
        .and_then(|c| c.first());
    let mut s = Summary::default();
    s.section(
        "General",
        vec![
            ("name".into(), n.name.clone().unwrap_or_default()),
            ("driver".into(), n.driver.clone().unwrap_or_default()),
            ("scope".into(), n.scope.clone().unwrap_or_default()),
            (
                "subnet".into(),
                cfg.and_then(|c| c.subnet.clone()).unwrap_or_default(),
            ),
            (
                "gateway".into(),
                cfg.and_then(|c| c.gateway.clone()).unwrap_or_default(),
            ),
            (
                "internal".into(),
                n.internal.unwrap_or_default().to_string(),
            ),
        ],
    );
    let mut conns: Vec<(String, String)> = n
        .containers
        .clone()
        .unwrap_or_default()
        .into_values()
        .map(|c| {
            (
                c.name.unwrap_or_default(),
                c.ipv4_address.unwrap_or_default(),
            )
        })
        .collect();
    conns.sort();
    s.section("Connected containers", conns);
    Ok(DetailResult::Loaded {
        summary: s,
        raw: pretty(&n),
    })
}
