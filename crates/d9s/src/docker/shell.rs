//! `s`: find a shell in the container and attach the terminal to it.

use std::future::Future;
use std::io::Write;

use bollard::Docker;
use bollard::exec::{StartExecOptions, StartExecResults};
use bollard::models::ExecConfig;
use bollard::query_parameters::ResizeExecOptionsBuilder;
use futures::StreamExt;
use tokio::io::AsyncWriteExt;

use crate::config::{Config, LINUX_SHELLS};

pub const WINDOWS_SHELLS: [&str; 3] = ["pwsh", "powershell", "cmd"];

pub fn candidates(cfg: &Config, windows: bool) -> Vec<String> {
    if windows {
        WINDOWS_SHELLS.iter().map(|s| s.to_string()).collect()
    } else if cfg.shell.is_empty() {
        LINUX_SHELLS.iter().map(|s| s.to_string()).collect()
    } else {
        cfg.shell.clone()
    }
}

pub fn no_shell_message(cands: &[String]) -> String {
    format!("no shell found in this image (tried {})", cands.join(", "))
}

/// A command that exits 0 if `shell` exists — run directly, never through `sh`.
pub fn probe_cmd(shell: &str) -> Vec<String> {
    let base = shell.rsplit('/').next().unwrap_or(shell);
    let args: &[&str] = match base {
        "cmd" | "cmd.exe" => &["/c", "exit 0"],
        "pwsh" | "powershell" | "pwsh.exe" | "powershell.exe" => &["-Command", "exit 0"],
        _ => &["-c", "exit 0"],
    };
    std::iter::once(shell)
        .chain(args.iter().copied())
        .map(String::from)
        .collect()
}

pub trait ShellProber {
    fn exists(&self, container: &str, shell: &str) -> impl Future<Output = bool> + Send;
}

pub struct BollardProber(pub Docker);

impl ShellProber for BollardProber {
    async fn exists(&self, container: &str, shell: &str) -> bool {
        let cfg = ExecConfig {
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            cmd: Some(probe_cmd(shell)),
            ..Default::default()
        };
        let Ok(exec) = self.0.create_exec(container, cfg).await else {
            return false;
        };
        match self.0.start_exec(&exec.id, None::<StartExecOptions>).await {
            Ok(StartExecResults::Attached { mut output, .. }) => {
                while output.next().await.is_some() {}
            }
            Ok(StartExecResults::Detached) => {}
            Err(_) => return false,
        }
        matches!(self.0.inspect_exec(&exec.id).await, Ok(i) if i.exit_code == Some(0))
    }
}

pub async fn pick_shell<P: ShellProber>(
    p: &P,
    container: &str,
    cands: &[String],
) -> Option<String> {
    for c in cands {
        if p.exists(container, c).await {
            return Some(c.clone());
        }
    }
    None
}

/// Attach the (raw-mode) terminal to an interactive shell until it exits.
/// The caller has left the alternate screen; raw mode stays on.
pub async fn run_interactive(docker: &Docker, container: &str, shell: &str) -> anyhow::Result<()> {
    let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
    let term = std::env::var("TERM").unwrap_or_else(|_| "xterm-256color".into());
    let cfg = ExecConfig {
        attach_stdin: Some(true),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        tty: Some(true),
        console_size: Some(vec![h as usize, w as usize]),
        env: Some(vec![format!("TERM={term}")]),
        cmd: Some(vec![shell.to_string()]),
        ..Default::default()
    };
    let exec = docker.create_exec(container, cfg).await?;
    let opts = StartExecOptions {
        detach: false,
        tty: true,
        output_capacity: None,
    };
    let StartExecResults::Attached {
        mut output,
        mut input,
    } = docker.start_exec(&exec.id, Some(opts)).await?
    else {
        anyhow::bail!("exec started detached");
    };
    let resize = |w: u16, h: u16| {
        let (docker, id) = (docker.clone(), exec.id.clone());
        async move {
            let _ = docker
                .resize_exec(
                    &id,
                    ResizeExecOptionsBuilder::new()
                        .h(h as i32)
                        .w(w as i32)
                        .build(),
                )
                .await;
        }
    };
    resize(w, h).await;

    let (stdin_rx, stop) = stdin::spawn_reader();
    let mut stdin_rx = stdin_rx;
    #[cfg(unix)]
    let mut winch = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::window_change())?;
    let mut stdout = std::io::stdout();
    let result = loop {
        #[cfg(unix)]
        let winch_fut = winch.recv();
        #[cfg(not(unix))]
        let winch_fut = futures::future::pending::<Option<()>>();
        tokio::select! {
            chunk = output.next() => match chunk {
                Some(Ok(o)) => {
                    stdout.write_all(&o.into_bytes())?;
                    stdout.flush()?;
                }
                Some(Err(e)) => break Err(e.into()),
                None => break Ok(()),
            },
            bytes = stdin_rx.recv() => match bytes {
                Some(b) => {
                    if input.write_all(&b).await.is_err() {
                        break Ok(());
                    }
                }
                None => break Ok(()),
            },
            _ = winch_fut => {
                if let Ok((w, h)) = crossterm::terminal::size() {
                    resize(w, h).await;
                }
            }
        }
    };
    stop.stop();
    result
}

/// Reads raw stdin on a thread that can be stopped, so it never steals keys from the TUI afterwards.
mod stdin {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::sync::mpsc;

    pub struct Stop(Arc<AtomicBool>);

    impl Stop {
        pub fn stop(&self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    pub fn spawn_reader() -> (mpsc::UnboundedReceiver<Vec<u8>>, Stop) {
        let (tx, rx) = mpsc::unbounded_channel();
        let flag = Arc::new(AtomicBool::new(false));
        let f = flag.clone();
        std::thread::spawn(move || read_loop(tx, f));
        (rx, Stop(flag))
    }

    #[cfg(unix)]
    fn read_loop(tx: mpsc::UnboundedSender<Vec<u8>>, stop: Arc<AtomicBool>) {
        let mut buf = [0u8; 4096];
        while !stop.load(Ordering::SeqCst) {
            let mut pfd = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: pfd is a valid pollfd for the duration of the call.
            let ready = unsafe { libc::poll(&mut pfd, 1, 50) };
            if ready <= 0 || stop.load(Ordering::SeqCst) {
                continue;
            }
            // SAFETY: buf is valid for writes of buf.len() bytes.
            let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 || tx.send(buf[..n as usize].to_vec()).is_err() {
                return;
            }
        }
    }

    /// Windows: best effort (a blocked read may consume one key after the shell exits).
    #[cfg(not(unix))]
    fn read_loop(tx: mpsc::UnboundedSender<Vec<u8>>, stop: Arc<AtomicBool>) {
        use std::io::Read;
        let mut buf = [0u8; 1024];
        let mut stdin = std::io::stdin();
        while !stop.load(Ordering::SeqCst) {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    if stop.load(Ordering::SeqCst) || tx.send(buf[..n].to_vec()).is_err() {
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::collections::HashSet;

    struct Fake(HashSet<&'static str>);
    impl ShellProber for Fake {
        async fn exists(&self, _container: &str, shell: &str) -> bool {
            self.0.contains(shell)
        }
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn candidates_default_linux() {
        assert_eq!(
            candidates(&Config::default(), false),
            strs(&["bash", "zsh", "ash", "sh", "/busybox/sh"])
        );
    }

    #[test]
    fn candidates_config_override() {
        let c = Config {
            shell: strs(&["fish", "sh"]),
            ..Default::default()
        };
        assert_eq!(candidates(&c, false), strs(&["fish", "sh"]));
    }

    #[test]
    fn candidates_windows() {
        assert_eq!(
            candidates(&Config::default(), true),
            strs(&["pwsh", "powershell", "cmd"])
        );
    }

    #[tokio::test]
    async fn picks_first_existing_in_order() {
        let p = Fake(HashSet::from(["sh", "ash"]));
        let c = candidates(&Config::default(), false);
        assert_eq!(pick_shell(&p, "x", &c).await.as_deref(), Some("ash"));
        assert_eq!(pick_shell(&Fake(HashSet::new()), "x", &c).await, None);
    }

    #[test]
    fn none_found_message() {
        let c = candidates(&Config::default(), false);
        assert_eq!(
            no_shell_message(&c),
            "no shell found in this image (tried bash, zsh, ash, sh, /busybox/sh)"
        );
    }

    #[test]
    fn probe_commands_never_go_through_sh() {
        assert_eq!(probe_cmd("bash"), strs(&["bash", "-c", "exit 0"]));
        assert_eq!(
            probe_cmd("/busybox/sh"),
            strs(&["/busybox/sh", "-c", "exit 0"])
        );
        assert_eq!(probe_cmd("cmd"), strs(&["cmd", "/c", "exit 0"]));
        assert_eq!(probe_cmd("pwsh"), strs(&["pwsh", "-Command", "exit 0"]));
        assert_eq!(
            probe_cmd("powershell"),
            strs(&["powershell", "-Command", "exit 0"])
        );
    }

    #[tokio::test]
    #[ignore = "needs a running Docker engine"]
    async fn probe_real_alpine_finds_ash() {
        use crate::docker::endpoint::{ResolveInput, resolve};
        let name = "d9s-it-shell";
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        let out = std::process::Command::new("docker")
            .args(["run", "-d", "--name", name, "alpine", "sleep", "300"])
            .output()
            .unwrap();
        let id = String::from_utf8(out.stdout).unwrap().trim().to_string();
        let args = <crate::cli::Args as clap::Parser>::parse_from(["d9s"]);
        let docker =
            crate::docker::connect::connect(&resolve(&ResolveInput::from_process(&args)).unwrap())
                .unwrap();
        let got = pick_shell(
            &BollardProber(docker),
            &id,
            &candidates(&Config::default(), false),
        )
        .await;
        let _ = std::process::Command::new("docker")
            .args(["rm", "-f", name])
            .output();
        assert_eq!(got.as_deref(), Some("ash"));
    }
}
