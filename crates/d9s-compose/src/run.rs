use std::collections::VecDeque;
use std::ffi::OsString;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::{Compose, Error, Target};

const TAIL_LINES: usize = 20;

/// Which output stream a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Standard output.
    Stdout,
    /// Standard error (Compose writes progress here).
    Stderr,
}

/// One line of output from a running command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    /// The stream the line was written to.
    pub stream: Stream,
    /// The line, without its trailing newline.
    pub text: String,
}

/// A long-running Compose command whose output streams line by line.
///
/// Dropping it kills the child process.
pub struct RunningCommand {
    child: Child,
    rx: mpsc::UnboundedReceiver<OutputLine>,
    readers: Vec<JoinHandle<()>>,
    tail: Arc<Mutex<VecDeque<String>>>,
    command: String,
}

impl RunningCommand {
    /// The next output line, or `None` once both streams have closed.
    pub async fn next_line(&mut self) -> Option<OutputLine> {
        self.rx.recv().await
    }

    /// Kill the process and wait for it to exit.
    pub async fn cancel(&mut self) {
        let _ = self.child.kill().await;
        for r in self.readers.drain(..) {
            r.abort();
        }
    }

    /// Wait for the process to exit; a non-zero exit becomes [`Error::Failed`].
    pub async fn wait(mut self) -> Result<ExitStatus, Error> {
        let status = self.child.wait().await.map_err(|source| Error::Spawn {
            command: self.command.clone(),
            source,
        })?;
        for r in self.readers.drain(..) {
            let _ = r.await;
        }
        if status.success() {
            return Ok(status);
        }
        let tail = self
            .tail
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        Err(Error::Failed {
            command: self.command.clone(),
            code: status.code(),
            stderr_tail: tail,
        })
    }

    /// The command line being run, for display.
    pub fn command_line(&self) -> &str {
        &self.command
    }

    /// Start any command with its stdout and stderr streamed line by line, like the Compose
    /// commands. `command` is the line shown in messages and errors. The child is killed when
    /// the returned value is dropped.
    pub fn spawn(mut cmd: tokio::process::Command, command: String) -> Result<Self, Error> {
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|source| Error::Spawn {
            command: command.clone(),
            source,
        })?;
        let (tx, rx) = mpsc::unbounded_channel();
        let tail = Arc::new(Mutex::new(VecDeque::with_capacity(TAIL_LINES)));
        let readers = vec![
            spawn_reader(
                child.stdout.take().expect("piped"),
                Stream::Stdout,
                tx.clone(),
                None,
            ),
            spawn_reader(
                child.stderr.take().expect("piped"),
                Stream::Stderr,
                tx,
                Some(tail.clone()),
            ),
        ];
        Ok(Self {
            child,
            rx,
            readers,
            tail,
            command,
        })
    }
}

/// Options for `up`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpOptions {
    /// Run in the background (`-d`).
    pub detach: bool,
    /// Build images before starting (`--build`).
    pub build: bool,
    /// Recreate containers even if nothing changed (`--force-recreate`).
    pub force_recreate: bool,
    /// Only these services (all if empty).
    pub services: Vec<String>,
}

/// Which images `down` removes (`--rmi`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Rmi {
    /// Keep images.
    #[default]
    None,
    /// Remove images without a custom tag.
    Local,
    /// Remove all images used by services.
    All,
}

/// Options for `down`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownOptions {
    /// Also remove named and anonymous volumes (`-v`).
    pub volumes: bool,
    /// Remove containers for services not in the compose file (`--remove-orphans`).
    pub remove_orphans: bool,
    /// Remove images.
    pub rmi: Rmi,
    /// Shutdown timeout in seconds (`-t`).
    pub timeout: Option<u32>,
}

/// Options for `pull`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullOptions {
    /// Only these services (all if empty).
    pub services: Vec<String>,
}

/// Options for `build`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildOptions {
    /// Only these services (all if empty).
    pub services: Vec<String>,
    /// Do not use the build cache (`--no-cache`).
    pub no_cache: bool,
}

pub(crate) fn up_args(o: &UpOptions) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    if o.detach {
        a.push("-d".into());
    }
    if o.build {
        a.push("--build".into());
    }
    if o.force_recreate {
        a.push("--force-recreate".into());
    }
    a.extend(services(&o.services));
    a
}

pub(crate) fn down_args(o: &DownOptions) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    if o.volumes {
        a.push("-v".into());
    }
    if o.remove_orphans {
        a.push("--remove-orphans".into());
    }
    match o.rmi {
        Rmi::None => {}
        Rmi::Local => a.extend(["--rmi".into(), "local".into()]),
        Rmi::All => a.extend(["--rmi".into(), "all".into()]),
    }
    if let Some(t) = o.timeout {
        a.extend(["-t".into(), t.to_string().into()]);
    }
    a
}

fn services(v: &[String]) -> impl Iterator<Item = OsString> + '_ {
    v.iter().map(OsString::from)
}

impl Compose {
    /// `up` (with `-d` when `detach`).
    pub fn up(&self, t: &Target, o: &UpOptions) -> Result<RunningCommand, Error> {
        self.spawn(t, "up", up_args(o))
    }

    /// `down`.
    pub fn down(&self, t: &Target, o: &DownOptions) -> Result<RunningCommand, Error> {
        self.spawn(t, "down", down_args(o))
    }

    /// `pull`.
    pub fn pull(&self, t: &Target, o: &PullOptions) -> Result<RunningCommand, Error> {
        self.spawn(t, "pull", services(&o.services).collect())
    }

    /// `build`.
    pub fn build(&self, t: &Target, o: &BuildOptions) -> Result<RunningCommand, Error> {
        let mut a: Vec<OsString> = Vec::new();
        if o.no_cache {
            a.push("--no-cache".into());
        }
        a.extend(services(&o.services));
        self.spawn(t, "build", a)
    }

    /// `start` the given services (all if empty).
    pub fn start(&self, t: &Target, svcs: &[String]) -> Result<RunningCommand, Error> {
        self.spawn(t, "start", services(svcs).collect())
    }

    /// `stop` the given services (all if empty).
    pub fn stop(&self, t: &Target, svcs: &[String]) -> Result<RunningCommand, Error> {
        self.spawn(t, "stop", services(svcs).collect())
    }

    /// `restart` the given services (all if empty).
    pub fn restart(&self, t: &Target, svcs: &[String]) -> Result<RunningCommand, Error> {
        self.spawn(t, "restart", services(svcs).collect())
    }

    fn spawn(&self, t: &Target, sub: &str, args: Vec<OsString>) -> Result<RunningCommand, Error> {
        let mut pre: Vec<OsString> = vec!["--ansi".into(), "never".into()];
        if self.supports_progress_flag() {
            pre.extend(["--progress".into(), "plain".into()]);
        }
        let command = self.display(t, &pre, sub, &args);
        RunningCommand::spawn(self.command(t, &pre, sub, &args), command)
    }
}

fn spawn_reader(
    r: impl AsyncRead + Unpin + Send + 'static,
    stream: Stream,
    tx: mpsc::UnboundedSender<OutputLine>,
    tail: Option<Arc<Mutex<VecDeque<String>>>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut lines = BufReader::new(r).lines();
        while let Ok(Some(text)) = lines.next_line().await {
            if let Some(t) = &tail {
                let mut t = t.lock().unwrap();
                if t.len() == TAIL_LINES {
                    t.pop_front();
                }
                t.push_back(text.clone());
            }
            let _ = tx.send(OutputLine { stream, text });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn down_args_all() {
        let o = DownOptions {
            volumes: true,
            remove_orphans: true,
            rmi: Rmi::Local,
            timeout: Some(5),
        };
        assert_eq!(
            down_args(&o),
            s(&["-v", "--remove-orphans", "--rmi", "local", "-t", "5"])
        );
    }

    #[test]
    fn up_args_all() {
        let o = UpOptions {
            detach: true,
            build: true,
            force_recreate: true,
            services: vec!["web".into()],
        };
        assert_eq!(
            up_args(&o),
            s(&["-d", "--build", "--force-recreate", "web"])
        );
    }

    #[test]
    fn up_args_default() {
        assert!(up_args(&UpOptions::default()).is_empty());
    }

    #[test]
    fn down_args_default() {
        assert!(down_args(&DownOptions::default()).is_empty());
    }
}
