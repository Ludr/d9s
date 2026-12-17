//! The `Events:` section of the container summary: raw events from the Docker daemon, merged
//! into kubectl-style rows (`Type  Reason  Age  From  Message`).

use std::collections::VecDeque;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::ui::views::containers::humanize_age;

/// One container event, reduced to the fields the section shows.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerEvent {
    /// Unix seconds.
    pub time: i64,
    pub action: String,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub image: Option<String>,
    pub old_name: Option<String>,
}

/// The events of the open container page; at most [`EventLog::CAP`], the daemon's own buffer size.
#[derive(Debug, Default)]
pub struct EventLog {
    events: VecDeque<ContainerEvent>,
    pub error: Option<String>,
}

impl EventLog {
    pub const CAP: usize = 256;

    /// Keep `e` unless it is an exec event, dropping the oldest beyond [`EventLog::CAP`].
    pub fn push(&mut self, e: ContainerEvent) {
        if e.action.starts_with("exec_") {
            return;
        }
        if self.events.len() == Self::CAP {
            self.events.pop_front();
        }
        self.events.push_back(e);
    }

    pub fn events(&self) -> &VecDeque<ContainerEvent> {
        &self.events
    }
}

/// One merged line of the section.
#[derive(Debug, Clone, PartialEq)]
pub struct EventRow {
    pub warning: bool,
    pub reason: String,
    pub from: &'static str,
    pub message: String,
    pub count: usize,
    pub first: i64,
    pub last: i64,
}

fn signal_name(n: i32) -> Option<&'static str> {
    Some(match n {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        6 => "SIGABRT",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        15 => "SIGTERM",
        _ => return None,
    })
}

fn describe_signal(s: &str) -> String {
    match s.parse().ok().and_then(signal_name) {
        Some(name) => format!("signal {s} ({name})"),
        None => format!("signal {s}"),
    }
}

/// Events in order, merged by (type, reason, from, message) and ordered by each row's latest
/// event (event order, not seconds, so same-second rows keep the order they happened in).
/// A `die` is a Warning unless its exit code is 0 or 128 + the signal of the `kill` before it.
pub fn rows(events: &VecDeque<ContainerEvent>) -> Vec<EventRow> {
    // Each row with the position of its latest event.
    let mut out: Vec<(EventRow, usize)> = Vec::new();
    let mut last_kill: Option<String> = None;
    for (i, e) in events.iter().enumerate() {
        let (reason, from, message, warning) = match e.action.split_once(": ") {
            Some(("health_status", status)) => (
                "health_status".to_string(),
                "healthcheck",
                status.to_string(),
                status == "unhealthy",
            ),
            _ => {
                let a = e.action.as_str();
                let (message, warning) = match a {
                    "kill" => {
                        let sig = e.signal.clone().unwrap_or_default();
                        // A SIGKILL right after another signal: the container ignored its stop
                        // signal (SIGTERM, or the image's STOPSIGNAL) until the timeout.
                        let ignored = last_kill.take().filter(|s| s != "9" && sig == "9");
                        let mut m = describe_signal(&sig);
                        if let Some(prev) = &ignored {
                            let name = prev.parse().ok().and_then(signal_name);
                            m.push_str(&format!(
                                ": still running after {}",
                                name.map_or_else(|| format!("signal {prev}"), String::from)
                            ));
                        }
                        last_kill = Some(sig);
                        (m, ignored.is_some())
                    }
                    "die" => {
                        let code = e.exit_code.unwrap_or_default();
                        let killed_by = last_kill.take().and_then(|s| s.parse::<i32>().ok());
                        let mut m = format!("exit code {code}");
                        if let Some(name) = (code > 128).then(|| signal_name(code - 128)).flatten()
                        {
                            m.push_str(&format!(" ({name})"));
                        }
                        (m, code != 0 && killed_by.map(|s| 128 + s) != Some(code))
                    }
                    "oom" => (String::new(), true),
                    "create" => (
                        e.image
                            .as_ref()
                            .map(|i| format!("image {i}"))
                            .unwrap_or_default(),
                        false,
                    ),
                    "rename" => (
                        e.old_name
                            .as_ref()
                            .map(|o| format!("from {o}"))
                            .unwrap_or_default(),
                        false,
                    ),
                    _ => (String::new(), false),
                };
                (a.to_string(), "docker", message, warning)
            }
        };
        match out.iter_mut().find(|(r, _)| {
            r.warning == warning && r.reason == reason && r.from == from && r.message == message
        }) {
            Some((r, last_i)) => {
                r.count += 1;
                r.last = e.time;
                *last_i = i;
            }
            None => out.push((
                EventRow {
                    warning,
                    reason,
                    from,
                    message,
                    count: 1,
                    first: e.time,
                    last: e.time,
                },
                i,
            )),
        }
    }
    out.sort_by_key(|(_, i)| *i);
    out.into_iter().map(|(r, _)| r).collect()
}

/// The section as text lines, laid out like `kubectl describe`.
pub fn event_lines(log: &EventLog, now: i64) -> Vec<Line<'static>> {
    let title = Style::new().fg(Color::Cyan).bold();
    // Rows received before the stream stopped stay; one line says it is no longer live.
    let stopped = log.error.as_ref().map(|e| {
        Line::from(Span::styled(
            format!("  (event stream stopped: {e}; reopen the page to resume)"),
            Style::new().fg(Color::Red),
        ))
    });
    let rows = rows(log.events());
    if rows.is_empty() {
        let mut out = vec![Line::from(Span::styled("Events: <none>", title))];
        out.extend(stopped);
        return out;
    }
    let mut table: Vec<(bool, [String; 5])> = vec![
        (
            false,
            ["Type", "Reason", "Age", "From", "Message"].map(String::from),
        ),
        (
            false,
            ["----", "------", "---", "----", "-------"].map(String::from),
        ),
    ];
    for r in rows {
        let mut age = humanize_age(now - r.last);
        if r.count > 1 {
            age = format!("{age} (x{} over {})", r.count, humanize_age(now - r.first));
        }
        let kind = if r.warning { "Warning" } else { "Normal" };
        table.push((
            r.warning,
            [kind.into(), r.reason, age, r.from.into(), r.message],
        ));
    }
    let widths: Vec<usize> = (0..5)
        .map(|i| {
            table
                .iter()
                .map(|(_, c)| c[i].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = vec![Line::from(Span::styled("Events:", title))];
    for (warning, cells) in table {
        let mut text = String::from(" ");
        for (i, c) in cells.iter().enumerate() {
            text.push(' ');
            if i == 4 {
                text.push_str(c);
            } else {
                text.push_str(&format!("{c:<w$} ", w = widths[i]));
            }
        }
        let style = if warning {
            Style::new().fg(Color::Yellow)
        } else {
            Style::new()
        };
        out.push(Line::from(Span::styled(text.trim_end().to_string(), style)));
    }
    out.extend(stopped);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(time: i64, action: &str) -> ContainerEvent {
        ContainerEvent {
            time,
            action: action.into(),
            exit_code: None,
            signal: None,
            image: None,
            old_name: None,
        }
    }

    impl ContainerEvent {
        fn exit(mut self, n: i32) -> Self {
            self.exit_code = Some(n);
            self
        }
        fn signal(mut self, s: &str) -> Self {
            self.signal = Some(s.into());
            self
        }
        fn image(mut self, s: &str) -> Self {
            self.image = Some(s.into());
            self
        }
        fn old(mut self, s: &str) -> Self {
            self.old_name = Some(s.into());
            self
        }
    }

    fn log(evs: Vec<ContainerEvent>) -> EventLog {
        let mut l = EventLog::default();
        for e in evs {
            l.push(e);
        }
        l
    }

    /// (warning, reason, message) per row.
    fn summary(evs: Vec<ContainerEvent>) -> Vec<(bool, String, String)> {
        rows(log(evs).events())
            .into_iter()
            .map(|r| (r.warning, r.reason, r.message))
            .collect()
    }

    fn row(w: bool, reason: &str, msg: &str) -> (bool, String, String) {
        (w, reason.into(), msg.into())
    }

    fn text(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn exec_events_are_not_stored() {
        let l = log(vec![
            ev(1, "exec_create: true"),
            ev(2, "exec_start: true"),
            ev(3, "exec_die").exit(0),
        ]);
        assert!(l.events().is_empty());
    }

    #[test]
    fn buffer_caps_at_256_dropping_oldest() {
        let l = log((0..300).map(|t| ev(t, "start")).collect());
        assert_eq!(l.events().len(), 256);
        assert_eq!(l.events().front().unwrap().time, 44);
    }

    #[test]
    fn graceful_stop_is_normal() {
        assert_eq!(
            summary(vec![
                ev(1, "kill").signal("15"),
                ev(2, "stop"),
                ev(3, "die").exit(143)
            ]),
            [
                row(false, "kill", "signal 15 (SIGTERM)"),
                row(false, "stop", ""),
                row(false, "die", "exit code 143 (SIGTERM)"),
            ]
        );
    }

    #[test]
    fn stop_timeout_kill_is_warning() {
        assert_eq!(
            summary(vec![
                ev(1, "kill").signal("15"),
                ev(4, "kill").signal("9"),
                ev(4, "stop"),
                ev(4, "die").exit(137)
            ]),
            [
                row(false, "kill", "signal 15 (SIGTERM)"),
                row(
                    true,
                    "kill",
                    "signal 9 (SIGKILL): still running after SIGTERM"
                ),
                row(false, "stop", ""),
                row(false, "die", "exit code 137 (SIGKILL)"),
            ]
        );
    }

    #[test]
    fn docker_kill_is_normal() {
        assert_eq!(
            summary(vec![ev(1, "kill").signal("9"), ev(1, "die").exit(137)]),
            [
                row(false, "kill", "signal 9 (SIGKILL)"),
                row(false, "die", "exit code 137 (SIGKILL)"),
            ]
        );
    }

    #[test]
    fn oom_is_warning() {
        assert_eq!(
            summary(vec![ev(1, "oom"), ev(1, "die").exit(137)]),
            [
                row(true, "oom", ""),
                row(true, "die", "exit code 137 (SIGKILL)")
            ]
        );
    }

    #[test]
    fn nonzero_exit_is_warning_zero_is_normal() {
        assert_eq!(
            summary(vec![ev(1, "die").exit(3), ev(2, "die").exit(0)]),
            [
                row(true, "die", "exit code 3"),
                row(false, "die", "exit code 0")
            ]
        );
    }

    #[test]
    fn health_status_split() {
        let l = log(vec![
            ev(1, "health_status: healthy"),
            ev(2, "health_status: unhealthy"),
        ]);
        let r = rows(l.events());
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|r| r.reason == "health_status"));
        assert!(r.iter().all(|r| r.from == "healthcheck"));
        assert_eq!((r[0].warning, r[0].message.as_str()), (false, "healthy"));
        assert_eq!((r[1].warning, r[1].message.as_str()), (true, "unhealthy"));
    }

    #[test]
    fn create_and_rename_messages() {
        let r = rows(
            log(vec![
                ev(1, "create").image("alpine"),
                ev(2, "rename").old("/a"),
            ])
            .events(),
        );
        assert_eq!(r[0].message, "image alpine");
        assert_eq!(r[1].message, "from /a");
        assert!(r.iter().all(|r| r.from == "docker"));
    }

    #[test]
    fn repeats_merge_and_order_by_last() {
        let r = rows(
            log(vec![
                ev(10, "start"),
                ev(20, "die").exit(1),
                ev(30, "start"),
                ev(40, "die").exit(1),
            ])
            .events(),
        );
        let got: Vec<_> = r
            .iter()
            .map(|r| (r.reason.as_str(), r.count, r.first, r.last))
            .collect();
        assert_eq!(got, [("start", 2, 10, 30), ("die", 2, 20, 40)]);
    }

    #[test]
    fn same_second_rows_follow_event_order() {
        let r = rows(
            log(vec![
                ev(5, "die").exit(0),
                ev(9, "kill").signal("9"),
                ev(9, "die").exit(0),
            ])
            .events(),
        );
        let got: Vec<_> = r.iter().map(|r| (r.reason.as_str(), r.count)).collect();
        assert_eq!(got, [("kill", 1), ("die", 2)]);
    }

    #[test]
    fn unknown_signal_shown_raw() {
        assert_eq!(
            summary(vec![ev(1, "kill").signal("HUP"), ev(2, "resize")]),
            [row(false, "kill", "signal HUP"), row(false, "resize", "")]
        );
    }

    #[test]
    fn lines_none() {
        assert_eq!(
            text(&event_lines(&EventLog::default(), 0)),
            ["Events: <none>"]
        );
    }

    #[test]
    fn lines_error() {
        let l = EventLog {
            error: Some("boom".into()),
            ..Default::default()
        };
        assert_eq!(
            text(&event_lines(&l, 0)),
            [
                "Events: <none>",
                "  (event stream stopped: boom; reopen the page to resume)"
            ]
        );
    }

    #[test]
    fn stream_end_keeps_rows_and_says_stopped() {
        let mut l = log(vec![ev(1, "oom"), ev(1, "die").exit(137)]);
        l.error = Some("event stream ended".into());
        let t = text(&event_lines(&l, 5));
        assert!(t.iter().any(|l| l.contains("oom")), "{t:?}");
        assert!(t.iter().any(|l| l.contains("die")), "{t:?}");
        assert_eq!(
            t.last().unwrap(),
            "  (event stream stopped: event stream ended; reopen the page to resume)"
        );
    }

    #[test]
    fn stop_timeout_with_other_stop_signal_is_warning() {
        assert_eq!(
            summary(vec![
                ev(1, "kill").signal("3"),
                ev(4, "kill").signal("9"),
                ev(4, "stop"),
                ev(4, "die").exit(137)
            ]),
            [
                row(false, "kill", "signal 3 (SIGQUIT)"),
                row(
                    true,
                    "kill",
                    "signal 9 (SIGKILL): still running after SIGQUIT"
                ),
                row(false, "stop", ""),
                row(false, "die", "exit code 137 (SIGKILL)"),
            ]
        );
    }

    #[test]
    fn lines_layout() {
        let l = log(vec![
            ev(100, "start"),
            ev(100, "die").exit(1),
            ev(160, "die").exit(1),
        ]);
        let t = text(&event_lines(&l, 220));
        assert_eq!(t[0], "Events:");
        assert!(t[1].starts_with("  Type"), "{t:?}");
        for h in ["Reason", "Age", "From", "Message"] {
            assert!(t[1].contains(h), "{t:?}");
        }
        assert!(t[2].starts_with("  ----"), "{t:?}");
        assert!(
            t.iter().any(|l| l.contains("Warning")
                && l.contains("die")
                && l.contains("1m (x2 over 2m)")),
            "{t:?}"
        );
    }
}
