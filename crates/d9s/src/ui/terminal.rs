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
        force_full_redraw(&mut t)?;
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
    force_full_redraw(term)
}

/// Clear the screen and make the next draw repaint everything. Unlike `Terminal::clear`, this
/// doesn't ask the terminal where the cursor is, which can wait for a key press after a shell.
pub fn force_full_redraw<B: ratatui::backend::Backend>(
    t: &mut Terminal<B>,
) -> Result<(), B::Error> {
    let size = t.size()?;
    // for a fullscreen viewport, resize clears the screen and resets the previous frame
    t.resize(ratatui::layout::Rect::new(0, 0, size.width, size.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An in-memory backend that fails any cursor-position query (a real terminal would have
    /// to answer one) and counts the cells each draw writes. Works without a tty, as on CI.
    struct NoCursorQuery {
        inner: ratatui::backend::TestBackend,
        drawn: usize,
    }

    /// TestBackend never fails (its error type is uninhabited).
    fn ok<T>(r: Result<T, std::convert::Infallible>) -> io::Result<T> {
        match r {
            Ok(v) => Ok(v),
            Err(e) => match e {},
        }
    }

    impl ratatui::backend::Backend for NoCursorQuery {
        type Error = io::Error;
        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
        {
            let cells: Vec<_> = content.collect();
            self.drawn += cells.len();
            ok(self.inner.draw(cells.into_iter()))
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            ok(self.inner.hide_cursor())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            ok(self.inner.show_cursor())
        }
        fn get_cursor_position(&mut self) -> io::Result<ratatui::layout::Position> {
            Err(io::Error::other(
                "asked the terminal for the cursor position",
            ))
        }
        fn set_cursor_position<P: Into<ratatui::layout::Position>>(
            &mut self,
            p: P,
        ) -> io::Result<()> {
            ok(self.inner.set_cursor_position(p))
        }
        fn clear(&mut self) -> io::Result<()> {
            ok(self.inner.clear())
        }
        fn clear_region(&mut self, t: ratatui::backend::ClearType) -> io::Result<()> {
            ok(self.inner.clear_region(t))
        }
        fn size(&self) -> io::Result<ratatui::layout::Size> {
            ok(self.inner.size())
        }
        fn window_size(&mut self) -> io::Result<ratatui::backend::WindowSize> {
            ok(self.inner.window_size())
        }
        fn flush(&mut self) -> io::Result<()> {
            ok(self.inner.flush())
        }
    }

    /// Returning from a shell must not ask the terminal for the cursor position: the reply can
    /// be swallowed by crossterm's reader from before the shell, which left the screen black
    /// until a key press, or made d9s quit ("cursor position could not be read").
    #[test]
    fn full_redraw_does_not_query_the_cursor_and_repaints_everything() {
        let backend = NoCursorQuery {
            inner: ratatui::backend::TestBackend::new(20, 3),
            drawn: 0,
        };
        let mut t = Terminal::new(backend).unwrap();
        let frame = |f: &mut ratatui::Frame| f.render_widget("hello", f.area());
        t.draw(frame).unwrap();
        t.backend_mut().drawn = 0;
        t.draw(frame).unwrap();
        assert_eq!(
            t.backend().drawn,
            0,
            "an unchanged frame normally writes nothing"
        );
        t.clear()
            .expect_err("sanity: Terminal::clear asks for the cursor");
        force_full_redraw(&mut t).expect("no cursor query");
        t.draw(frame).unwrap();
        // the screen was cleared, so the whole frame's content ("hello") is written again
        assert_eq!(
            t.backend().drawn,
            "hello".len(),
            "frame repainted after the redraw"
        );
    }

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
