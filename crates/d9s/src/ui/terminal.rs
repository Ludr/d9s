use std::io::{self, Stdout};

use crossterm::cursor::Show;
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

pub type Term = Terminal<CrosstermBackend<Stdout>>;

pub fn setup() -> io::Result<Term> {
    enable_raw_mode()?;
    let entered = (|| {
        execute!(io::stdout(), EnterAlternateScreen)?;
        let mut t = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        t.hide_cursor()?;
        t.clear()?;
        Ok(t)
    })();
    if entered.is_err() {
        let _ = restore();
    }
    entered
}

/// Leave raw mode and the alternate screen; safe to call repeatedly.
pub fn restore() -> io::Result<()> {
    let raw = disable_raw_mode();
    let screen = execute!(io::stdout(), LeaveAlternateScreen, Show);
    raw.and(screen)
}

/// Restore the terminal before the panic message prints, then exit: tokio would catch a panic
/// in a background task and keep the UI running on a terminal that is no longer in raw mode.
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore();
        prev(info);
        std::process::exit(101);
    }));
}

/// Leave the alternate screen for an interactive shell; raw mode stays on so keys pass through.
pub fn leave_for_shell() -> io::Result<()> {
    execute!(io::stdout(), LeaveAlternateScreen, Show)
}

/// Return from a shell to the TUI.
pub fn back_from_shell(term: &mut Term) -> io::Result<()> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    term.hide_cursor()?;
    term.clear()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs this test again in a child process with `D9S_PANIC_CHILD` set.
    fn child(name: &str) -> std::process::Output {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env("D9S_PANIC_CHILD", "1")
            .output()
            .unwrap()
    }

    #[test]
    fn panic_in_a_background_task_restores_and_exits() {
        const NAME: &str = "ui::terminal::tests::panic_in_a_background_task_restores_and_exits";
        if std::env::var_os("D9S_PANIC_CHILD").is_some() {
            install_panic_hook();
            let _ = std::thread::spawn(|| panic!("boom in a task")).join();
            // a UI loop would keep drawing on a restored (cooked) terminal from here
            std::thread::sleep(std::time::Duration::from_millis(200));
            return;
        }
        let out = child(NAME);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("\x1b[?1049l"),
            "alternate screen left: {stdout:?}"
        );
        assert!(String::from_utf8_lossy(&out.stderr).contains("boom in a task"));
        assert_eq!(out.status.code(), Some(101), "a panic anywhere ends d9s");
    }
}
