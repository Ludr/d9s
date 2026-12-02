#![allow(dead_code)]
use std::path::PathBuf;

/// Copies the fake docker script to `<tmp>/fake-<spec>` so its behaviour is
/// encoded in its name (tests run in parallel, so no env vars).
pub fn fake(spec: &str) -> (tempfile::TempDir, PathBuf) {
    fake_with_output(spec, None)
}

pub fn fake_with_output(spec: &str, out: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fake-docker.sh");
    let dst = dir.path().join(format!("fake-{spec}"));
    std::fs::copy(&src, &dst).unwrap();
    if let Some(o) = out {
        std::fs::write(dst.with_file_name(format!("fake-{spec}.out")), o).unwrap();
    }
    (dir, dst)
}
