use std::io::{self, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::Show;
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

pub type Term = Terminal<CrosstermBackend<Stdout>>;

/// Set whenever `restore` runs (observable in tests).
pub(crate) static RESTORED: AtomicBool = AtomicBool::new(false);

pub fn setup() -> io::Result<Term> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut t = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    t.hide_cursor()?;
    t.clear()?;
    Ok(t)
}

/// Leave raw mode and the alternate screen; safe to call repeatedly.
pub fn restore() -> io::Result<()> {
    RESTORED.store(true, Ordering::SeqCst);
    let raw = disable_raw_mode();
    let screen = execute!(io::stdout(), LeaveAlternateScreen, Show);
    raw.and(screen)
}

/// Restore the terminal before the panic message prints.
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore();
        prev(info);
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

/// Hand the terminal to `f` (e.g. an interactive shell), then take it back.
pub fn suspend<T>(term: &mut Term, f: impl FnOnce() -> T) -> io::Result<T> {
    restore()?;
    let out = f();
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    term.hide_cursor()?;
    term.clear()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn panic_hook_restores_terminal() {
        RESTORED.store(false, Ordering::SeqCst);
        install_panic_hook();
        let r = std::panic::catch_unwind(|| panic!("boom"));
        assert!(r.is_err());
        assert!(RESTORED.load(Ordering::SeqCst));
        let _ = std::panic::take_hook();
    }
}
