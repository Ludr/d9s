//! Streams container logs into the UI as `AppMsg::Log` lines.

use bollard::Docker;
use bollard::container::LogOutput;
use bollard::query_parameters::LogsOptionsBuilder;
use futures::StreamExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::ui::app::AppMsg;
use crate::ui::views::logs::LogLine;

/// One task per container; all stop when `cancel` fires.
pub fn spawn_log_streams(
    docker: &Docker,
    generation: u64,
    ids: Vec<(String, Option<String>)>,
    tail: usize,
    tx: UnboundedSender<AppMsg>,
    cancel: CancellationToken,
) {
    for (id, prefix) in ids {
        let (docker, tx, cancel) = (docker.clone(), tx.clone(), cancel.clone());
        tokio::spawn(async move {
            let opts = LogsOptionsBuilder::new()
                .follow(true)
                .stdout(true)
                .stderr(true)
                .timestamps(true)
                .tail(&tail.to_string())
                .build();
            let mut stream = docker.logs(&id, Some(opts));
            let mut carry = [LineSplitter::default(), LineSplitter::default()];
            loop {
                let item = tokio::select! {
                    _ = cancel.cancelled() => return,
                    i = stream.next() => i,
                };
                let (stderr, bytes) = match item {
                    Some(Ok(LogOutput::StdErr { message })) => (true, message),
                    Some(Ok(LogOutput::StdOut { message } | LogOutput::Console { message })) => {
                        (false, message)
                    }
                    Some(Ok(LogOutput::StdIn { .. })) => continue,
                    Some(Err(e)) => {
                        let text = format!("— log stream error: {e} —");
                        let _ = tx.send(AppMsg::Log(
                            generation,
                            LogLine {
                                prefix: prefix.clone(),
                                stderr: true,
                                ts: None,
                                text,
                            },
                        ));
                        return;
                    }
                    None => return,
                };
                for raw in carry[stderr as usize].push(&bytes) {
                    let line = parse_line(&raw, prefix.clone(), stderr);
                    if tx.send(AppMsg::Log(generation, line)).is_err() {
                        return;
                    }
                }
            }
        });
    }
}

/// Splits a byte stream into lines with bounded memory: an overlong line is emitted once,
/// cut at `MAX_LINE_BYTES` with `…`, and the rest of it is skipped up to its newline.
#[derive(Default)]
pub struct LineSplitter {
    buf: Vec<u8>,
    /// Inside an overlong line whose head was already emitted.
    skipping: bool,
}

impl LineSplitter {
    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<String> {
        use crate::ui::views::logs::MAX_LINE_BYTES;
        let mut out = Vec::new();
        while !bytes.is_empty() {
            match bytes.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    if !std::mem::take(&mut self.skipping) {
                        self.buf.extend_from_slice(&bytes[..i]);
                        let line = String::from_utf8_lossy(&self.buf);
                        out.push(line.trim_end_matches('\r').to_string());
                    }
                    self.buf.clear();
                    bytes = &bytes[i + 1..];
                }
                None => {
                    if !self.skipping {
                        let room = MAX_LINE_BYTES - self.buf.len();
                        self.buf.extend_from_slice(&bytes[..bytes.len().min(room)]);
                        if bytes.len() >= room {
                            let mut line = String::from_utf8_lossy(&self.buf).into_owned();
                            while line.len() > MAX_LINE_BYTES {
                                line.pop();
                            }
                            line.push('…');
                            out.push(line);
                            self.buf.clear();
                            self.skipping = true;
                        }
                    }
                    bytes = &[];
                }
            }
        }
        out
    }

    #[cfg(test)]
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }
}

/// Split Docker's RFC3339 timestamp prefix from the text.
pub fn parse_line(raw: &str, prefix: Option<String>, stderr: bool) -> LogLine {
    match raw.split_once(' ') {
        Some((ts, text)) if ts.len() >= 20 && ts.as_bytes()[4] == b'-' && ts.ends_with('Z') => {
            LogLine {
                prefix,
                stderr,
                ts: Some(ts.to_string()),
                text: text.to_string(),
            }
        }
        _ => LogLine {
            prefix,
            stderr,
            ts: None,
            text: raw.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timestamp_prefix() {
        let l = parse_line(
            "2026-12-02T10:00:00.123456789Z hello world",
            Some("web".into()),
            false,
        );
        assert_eq!(l.ts.as_deref(), Some("2026-12-02T10:00:00.123456789Z"));
        assert_eq!(l.text, "hello world");
        assert_eq!(
            parse_line("no timestamp here", None, true).text,
            "no timestamp here"
        );
    }

    #[tokio::test]
    #[ignore = "needs a running Docker engine"]
    async fn streams_real_container_logs() {
        use crate::docker::endpoint::{ResolveInput, resolve};
        let name = "d9s-it-logs";
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        let out = std::process::Command::new("docker")
            .args([
                "run",
                "-d",
                "--name",
                name,
                "alpine",
                "sh",
                "-c",
                "echo out1; echo err1 >&2; sleep 300",
            ])
            .output()
            .unwrap();
        let id = String::from_utf8(out.stdout).unwrap().trim().to_string();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let args = <crate::cli::Args as clap::Parser>::parse_from(["d9s"]);
        let docker =
            crate::docker::connect::connect(&resolve(&ResolveInput::from_process(&args)).unwrap())
                .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        spawn_log_streams(&docker, 7, vec![(id, None)], 100, tx, cancel.clone());
        let mut got = Vec::new();
        while got.len() < 2 {
            match tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv()).await {
                Ok(Some(AppMsg::Log(7, l))) => got.push(l),
                other => panic!("unexpected {other:?}"),
            }
        }
        cancel.cancel();
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        assert!(got.iter().any(|l| l.text == "out1" && !l.stderr));
        assert!(got.iter().any(|l| l.text == "err1" && l.stderr));
    }
}

#[cfg(test)]
mod splitter_tests {
    use super::*;
    use crate::ui::views::logs::MAX_LINE_BYTES;

    #[test]
    fn splits_across_chunks() {
        let mut s = LineSplitter::default();
        assert!(s.push(b"hel").is_empty());
        assert_eq!(s.push(b"lo\nwor"), vec!["hello".to_string()]);
        assert_eq!(
            s.push(b"ld\r\n\n"),
            vec!["world".to_string(), String::new()]
        );
    }

    #[test]
    fn bounds_unterminated_input() {
        let mut s = LineSplitter::default();
        let chunk = vec![b'x'; 64 * 1024];
        let mut out = vec![];
        for _ in 0..160 {
            out.extend(s.push(&chunk)); // 10 MiB without a newline
            assert!(
                s.buffered() <= MAX_LINE_BYTES,
                "buffer grew to {}",
                s.buffered()
            );
        }
        assert_eq!(out.len(), 1, "one truncated line for the whole run");
        assert!(out[0].ends_with('…') && out[0].len() <= MAX_LINE_BYTES + 3);
        // the rest of the overlong line is dropped up to its newline, then splitting resumes
        assert_eq!(s.push(b"tail\nnext\n"), vec!["next".to_string()]);
    }
}
