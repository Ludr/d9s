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
    wait_until_executable(&dst);
    (dir, dst)
}

/// On Linux, a parallel test that forks while `copy` still holds the file open for writing
/// passes that handle to its child until the child execs; until then, running the copy fails
/// with ETXTBSY ("text file busy"). Wait for that to clear so tests don't see a spurious error.
fn wait_until_executable(path: &std::path::Path) {
    const ETXTBSY: i32 = 26;
    for _ in 0..200 {
        match std::process::Command::new(path)
            .arg("__probe")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            Err(e) if e.raw_os_error() == Some(ETXTBSY) => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            _ => return,
        }
    }
    panic!("{} stayed busy", path.display());
}
