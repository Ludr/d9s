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
