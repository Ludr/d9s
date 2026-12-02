#![cfg(unix)]
mod common;
use common::*;
use d9s_compose::{Compose, Error, Flavor, Version};

#[tokio::test]
async fn detects_plugin() {
    let (_d, f) = fake("plugin-echo-2.29.1");
    let c = Compose::detect_with(&f, "/nonexistent").await.unwrap();
    assert_eq!(c.flavor(), Flavor::Plugin);
    assert_eq!(
        c.version(),
        Version {
            major: 2,
            minor: 29,
            patch: 1
        }
    );
}

#[tokio::test]
async fn falls_back_to_standalone() {
    let (_d, f) = fake("standalone-echo-2.27.0");
    let c = Compose::detect_with("/nonexistent", &f).await.unwrap();
    assert_eq!(c.flavor(), Flavor::Standalone);
    assert_eq!(
        c.version(),
        Version {
            major: 2,
            minor: 27,
            patch: 0
        }
    );
}

#[tokio::test]
async fn rejects_v1() {
    let (_d, f) = fake("v1-echo");
    let e = Compose::detect_with(&f, &f).await.unwrap_err();
    assert!(matches!(e, Error::Unsupported { .. }), "{e:?}");
}

#[tokio::test]
async fn not_found() {
    let e = Compose::detect_with("/nonexistent", "/nonexistent")
        .await
        .unwrap_err();
    assert!(matches!(e, Error::NotFound), "{e:?}");
}

#[tokio::test]
async fn ps_runs_with_target_args() {
    let (_d, f) = fake("plugin-echo-2.29.1");
    let c = Compose::detect_with(&f, "/nonexistent").await.unwrap();
    let t = d9s_compose::Target::new()
        .docker_context("colima")
        .project_name("shop");
    let v = c.ps(&t).await.unwrap();
    assert_eq!(v.len(), 1);
    assert!(v[0].service.contains("-p shop"), "{}", v[0].service);
    assert!(
        v[0].service.contains("ps --all --format json"),
        "{}",
        v[0].service
    );
    assert_eq!(v[0].project, "colima"); // fake echoes DOCKER_CONTEXT into Project
}

#[tokio::test]
async fn ls_and_config_parse_cli_output() {
    let (_d, f) = fake_with_output(
        "plugin-fixture-2.29.1",
        Some(include_str!("fixtures/ls.json")),
    );
    let c = Compose::detect_with(&f, "/nonexistent").await.unwrap();
    assert_eq!(
        c.ls(&d9s_compose::Target::new()).await.unwrap()[0].name,
        "shop"
    );
    let (_d2, f2) = fake_with_output(
        "plugin-fixture-2.29.1",
        Some(include_str!("fixtures/config.json")),
    );
    let c2 = Compose::detect_with(&f2, "/nonexistent").await.unwrap();
    assert!(
        c2.config(&d9s_compose::Target::new())
            .await
            .unwrap()
            .services
            .contains_key("web")
    );
}

#[tokio::test]
async fn query_failure_is_failed_error() {
    let (_d, f) = fake("plugin-fail-2.29.1");
    let c = Compose::detect_with(&f, "/nonexistent").await.unwrap();
    let e = c.ps(&d9s_compose::Target::new()).await.unwrap_err();
    assert!(matches!(e, Error::Failed { code: Some(3), .. }), "{e:?}");
}
