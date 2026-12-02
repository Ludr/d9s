//! Frame-budget checks; run with `cargo test -p d9s --release perf_`.
//! (In-crate rather than `tests/perf.rs`: d9s is a binary crate, so integration tests can't
//! reach the UI.)

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::Config;
use crate::store::compose::{L_FILES, L_PROJECT, L_SERVICE, L_WORKDIR};
use crate::store::{ContainerRow, StatsSample, StoreUpdate};
use crate::ui::app::{App, ViewKind};
use crate::ui::testing::render_to_string;

const BUDGET: Duration = Duration::from_millis(16);

fn row(i: usize) -> ContainerRow {
    let project = format!("proj{}", i % 10);
    ContainerRow {
        id: format!("{i:064x}"),
        name: format!("{project}-svc{i}-1"),
        image: format!("registry.example.com/team/image-{i}:1.{i}"),
        image_id: format!("sha256:{i:064x}"),
        state: if i.is_multiple_of(3) {
            "exited"
        } else {
            "running"
        }
        .into(),
        status: "Up 2 hours (healthy)".into(),
        ports: vec![format!("0.0.0.0:{}->80/tcp", 8000 + i)],
        labels: BTreeMap::from([
            (L_PROJECT.to_string(), project.clone()),
            (L_SERVICE.to_string(), format!("svc{i}")),
            (L_WORKDIR.to_string(), format!("/home/me/{project}")),
            (
                L_FILES.to_string(),
                format!("/home/me/{project}/compose.yaml"),
            ),
        ]),
        created: 1_000,
        ..Default::default()
    }
}

fn app_with_100() -> App {
    let mut a = App::new(&Config::default());
    a.now = 100_000;
    a.on_update(StoreUpdate::ReplaceContainers((0..100).map(row).collect()));
    for i in 0..100 {
        let id = format!("{i:064x}");
        a.on_update(StoreUpdate::Stats(
            id,
            StatsSample {
                cpu_percent: 1.5,
                mem_bytes: 50_000_000,
                mem_limit: 0,
            },
        ));
    }
    a
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing: run with --release")]
fn perf_render_100_containers_under_16ms() {
    for view in [ViewKind::Containers { project: None }, ViewKind::Compose] {
        let mut a = app_with_100();
        a.goto(view.clone());
        let times: Vec<_> = (0..50usize)
            .map(|_| {
                a.dirty = true;
                let t = Instant::now();
                render_to_string(&mut a, 200, 50);
                t.elapsed()
            })
            .collect();
        let m = median(times);
        assert!(m < BUDGET, "{view:?}: median render {m:?}");
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing: run with --release")]
fn perf_filter_keystroke_under_16ms() {
    let mut a = app_with_100();
    a.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    let times: Vec<_> = (0..50usize)
        .map(|i| {
            let c = if i.is_multiple_of(2) {
                KeyCode::Char('a')
            } else {
                KeyCode::Backspace
            };
            let t = Instant::now();
            a.handle_key(KeyEvent::new(c, KeyModifiers::NONE));
            render_to_string(&mut a, 200, 50);
            t.elapsed()
        })
        .collect();
    let m = median(times);
    assert!(m < BUDGET, "median filter keystroke + render {m:?}");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing: run with --release")]
fn perf_apply_1000_events_under_16ms() {
    let mut a = app_with_100();
    let updates: Vec<_> = (0..1000)
        .map(|i| match i % 3 {
            0 => StoreUpdate::UpsertContainer(row(i % 150)),
            1 => StoreUpdate::Stats(
                format!("{:064x}", i % 100),
                StatsSample {
                    cpu_percent: 2.0,
                    mem_bytes: 1,
                    mem_limit: 0,
                },
            ),
            _ => StoreUpdate::RemoveContainer(format!("{:064x}", 100 + i % 50)),
        })
        .collect();
    let t = Instant::now();
    for u in updates {
        a.on_update(u);
    }
    a.after_updates(); // what the main loop does after draining a batch
    let e = t.elapsed();
    assert!(e < BUDGET, "1000 updates took {e:?}");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing: run with --release")]
fn perf_log_flood_100k_messages() {
    use crate::ui::app::{AppMsg, LogTarget, Screen, recv_batch};
    use crate::ui::views::logs::LogLine;
    let mut a = app_with_100();
    a.push(Screen::Logs(LogTarget::Container(format!("{:064x}", 1))));
    let g = a.logs.as_ref().unwrap().generation;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for i in 0..100_000 {
        let text = format!("flood {i} some typical log line with a few words in it");
        tx.send(AppMsg::Log(
            g,
            LogLine {
                prefix: None,
                stderr: false,
                ts: None,
                text,
            },
        ))
        .unwrap();
    }
    let t = Instant::now();
    let mut frames = 0;
    while let Ok(first) = rx.try_recv() {
        for m in recv_batch(&mut rx, first, 4096) {
            a.on_msg(m);
        }
        render_to_string(&mut a, 200, 50);
        frames += 1;
    }
    let e = t.elapsed();
    assert!(frames <= 100_000 / 4096 + 1, "{frames} frames");
    assert!(e < Duration::from_millis(500), "100k log lines took {e:?}");
    assert_eq!(a.logs.as_ref().unwrap().buf.len(), 10_000);
}
