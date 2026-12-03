//! Bulk mode: one action on every project the compose filter shows, confirmed once, run a
//! limited number at a time against the engine it was confirmed on.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use crate::docker::actions::{Action, ComposeOp};
use crate::docker::endpoint::Endpoint;
use crate::store::compose::{Project, ProjectStatus};
use crate::ui::app::{App, Dialog, DialogAction, Effect, Mode, ViewKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Up,
    Down,
    Recreate,
    Restart,
    StartStop,
    Pull,
    Build,
    Forget,
}

impl Verb {
    pub fn word(self) -> &'static str {
        match self {
            Verb::Up => "up",
            Verb::Down => "down",
            Verb::Recreate => "recreate",
            Verb::Restart => "restart",
            Verb::StartStop => "start/stop",
            Verb::Pull => "pull",
            Verb::Build => "build",
            Verb::Forget => "forget",
        }
    }

    /// Runs the `docker compose` CLI (so needs it).
    fn uses_cli(self) -> bool {
        matches!(
            self,
            Verb::Up | Verb::Down | Verb::Recreate | Verb::Pull | Verb::Build
        )
    }

    /// Why `p` is left out, if it is.
    fn skip_reason(self, p: &Project) -> Option<&'static str> {
        match self {
            Verb::Up | Verb::Recreate | Verb::Pull | Verb::Build
                if p.status == ProjectStatus::ComposeFileMissing =>
            {
                Some("compose file missing")
            }
            Verb::Restart | Verb::StartStop if p.container_ids.is_empty() => Some("no containers"),
            Verb::Forget
                if !matches!(
                    p.status,
                    ProjectStatus::Down | ProjectStatus::ComposeFileMissing
                ) =>
            {
                Some("not down")
            }
            _ => None,
        }
    }

    /// Down, forget, restart and start/stop use `bulk_limit_stop`; the rest `bulk_limit_start`.
    pub fn is_stop_class(self) -> bool {
        matches!(
            self,
            Verb::Down | Verb::Forget | Verb::Restart | Verb::StartStop
        )
    }
}

/// What one item runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    Compose(ComposeOp, Project),
    Api(Action),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemState {
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub name: String,
    pub work: Work,
    pub state: ItemState,
    /// Its output panel, once started.
    pub output: Option<usize>,
}

/// A confirmed-to-be set: the projects an action applies to, frozen when the key is pressed.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub verb: Verb,
    pub filter: String,
    pub projects: Vec<Project>,
    /// (project, reason) for projects the action can't apply to.
    pub skipped: Vec<(String, &'static str)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub done: usize,
    pub failed: usize,
    pub running: usize,
    pub queued: usize,
    pub cancelled: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bulk {
    pub verb: Verb,
    /// The engine the user confirmed on; every item runs against it.
    pub endpoint: Option<Endpoint>,
    pub items: Vec<Item>,
    pub limit: usize,
    /// The totals in the frame title were dismissed (bulk mode turned off).
    pub totals_hidden: bool,
}

impl Bulk {
    /// Queued → Running until `limit` run; the indexes started.
    pub fn start_next(&mut self) -> Vec<usize> {
        let mut free = self.limit.saturating_sub(self.totals().running);
        let mut started = vec![];
        for (i, it) in self.items.iter_mut().enumerate() {
            if free == 0 {
                break;
            }
            if it.state == ItemState::Queued {
                it.state = ItemState::Running;
                started.push(i);
                free -= 1;
            }
        }
        started
    }

    /// The item writing to `output` finished; false if no running item writes there.
    pub fn finish(&mut self, output: usize, r: &Result<(), String>) -> bool {
        let Some(it) = self
            .items
            .iter_mut()
            .find(|it| it.output == Some(output) && it.state == ItemState::Running)
        else {
            return false;
        };
        it.state = match r {
            Ok(()) => ItemState::Done,
            Err(e) => ItemState::Failed(e.clone()),
        };
        true
    }

    /// Queued → Cancelled (running items finish normally); how many were cancelled.
    pub fn cancel(&mut self) -> usize {
        let mut n = 0;
        for it in &mut self.items {
            if it.state == ItemState::Queued {
                it.state = ItemState::Cancelled;
                n += 1;
            }
        }
        n
    }

    pub fn is_running(&self) -> bool {
        let t = self.totals();
        t.running + t.queued > 0
    }

    pub fn totals(&self) -> Totals {
        let mut t = Totals::default();
        for it in &self.items {
            match it.state {
                ItemState::Queued => t.queued += 1,
                ItemState::Running => t.running += 1,
                ItemState::Done => t.done += 1,
                ItemState::Failed(_) => t.failed += 1,
                ItemState::Cancelled => t.cancelled += 1,
            }
        }
        t
    }

    pub fn state_of(&self, name: &str) -> Option<&ItemState> {
        self.items
            .iter()
            .find(|it| it.name == name)
            .map(|it| &it.state)
    }

    /// A project acted on singly loses its ✗ / cancelled mark.
    pub fn clear_mark(&mut self, name: &str) {
        for it in self.items.iter_mut().filter(|it| it.name == name) {
            if matches!(it.state, ItemState::Failed(_) | ItemState::Cancelled) {
                it.state = ItemState::Done;
            }
        }
    }
}

/// The bulk action whose progress the compose list shows: only on the engine it runs against,
/// so same-named projects elsewhere don't look busy.
pub fn shown(app: &App) -> Option<&Bulk> {
    let same = |a: &Endpoint, b: &Endpoint| a.context == b.context && a.host == b.host;
    app.bulk
        .as_ref()
        .filter(|b| matches!((&b.endpoint, &app.engine.endpoint), (Some(x), Some(y)) if same(x, y)))
}

/// A bulk action runs and its progress is on screen: `ctrl+b` cancels it.
pub fn cancellable(app: &App) -> bool {
    app.screen() == &crate::ui::app::Screen::List(ViewKind::Compose)
        && shown(app).is_some_and(|b| b.is_running())
}

/// The STATUS cell for a project in the bulk action; `None` shows its normal status.
pub fn cell_text(state: &ItemState, verb: Verb) -> Option<(String, Style)> {
    Some(match state {
        ItemState::Done => return None,
        ItemState::Queued => ("· queued".into(), Style::new().fg(Color::DarkGray)),
        ItemState::Running => (
            format!("▶ {}…", verb.word()),
            Style::new().fg(Color::Yellow),
        ),
        ItemState::Failed(e) => (
            match e.strip_prefix("exit code ") {
                Some(n) => format!("✗ failed (exit {n})"),
                None => format!("✗ {e}"),
            },
            Style::new().fg(Color::Red),
        ),
        ItemState::Cancelled => ("· cancelled".into(), Style::new().fg(Color::DarkGray)),
    })
}

/// What follows the frame title of the compose list, and whether the border is orange:
/// ` BULK ` in bulk mode, plus the totals while they're shown.
pub fn title_line(app: &App) -> Option<(Line<'static>, bool)> {
    let totals = shown(app)
        .filter(|b| b.is_running() || (app.bulk_mode && !b.totals_hidden))
        .map(|b| {
            let t = b.totals();
            let mut s = format!(
                "{} ✓ {} ✗ {} ▶ {} · {}",
                b.verb.word(),
                t.done,
                t.failed,
                t.running,
                t.queued
            );
            if t.cancelled > 0 {
                s.push_str(&format!(" cancelled {}", t.cancelled));
            }
            s
        });
    let orange = Style::new().fg(crate::ui::chrome::ORANGE).bold();
    match (app.bulk_mode, totals) {
        (true, t) => {
            let mut spans = vec![Span::styled(" BULK ", orange)];
            if let Some(t) = t {
                spans.push(Span::styled(format!("{t} "), orange));
            }
            Some((Line::from(spans), true))
        }
        (false, Some(t)) => Some((
            Line::from(Span::styled(format!(" {t} "), Style::new().bold())),
            false,
        )),
        (false, None) => None,
    }
}

/// The projects `verb` applies to: the compose rows the filter shows. `Err`: a status message.
pub fn plan(app: &App, verb: Verb) -> Result<Plan, String> {
    if let Some(b) = app.bulk.as_ref().filter(|b| b.is_running()) {
        return Err(format!("a bulk {} is still running", b.verb.word()));
    }
    if verb.uses_cli() {
        crate::ui::views::compose::compose_ready(app)?;
    }
    let filter = app.filter_of(&ViewKind::Compose).to_string();
    let mut projects = vec![];
    let mut skipped = vec![];
    for row in app.visible_rows(&ViewKind::Compose) {
        let Some(p) = app.project(&row.id) else {
            continue;
        };
        match verb.skip_reason(&p) {
            Some(why) => skipped.push((p.key.name.clone(), why)),
            None => projects.push(p),
        }
    }
    if projects.is_empty() && skipped.is_empty() {
        return Err("no projects match".into());
    }
    if projects.is_empty() {
        return Err(format!(
            "nothing to {}: {} skipped ({})",
            verb.word(),
            skipped.len(),
            reasons(&skipped).join(", ")
        ));
    }
    Ok(Plan {
        verb,
        filter,
        projects,
        skipped,
    })
}

/// Distinct skip reasons, in first-seen order.
fn reasons(skipped: &[(String, &'static str)]) -> Vec<&'static str> {
    let mut r: Vec<&'static str> = vec![];
    for (_, why) in skipped {
        if !r.contains(why) {
            r.push(why);
        }
    }
    r
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The confirmation for `plan`; `flags`: the down dialog's volumes/images checkboxes.
pub fn dialog(plan: Plan, flags: bool) -> Dialog {
    let n = plan.projects.len();
    let what = if n == 1 { "project" } else { "projects" };
    let word = plan.verb.word();
    let question = if plan.filter.is_empty() {
        format!("{} all {n} {what}?", capitalized(word))
    } else {
        format!(
            "{} {n} {what} matching /{}?",
            capitalized(word),
            plan.filter
        )
    };
    let mut body = vec![question];
    for why in reasons(&plan.skipped) {
        let k = plan.skipped.iter().filter(|(_, w)| *w == why).count();
        body.push(format!("{k} skipped: {why}"));
    }
    let names = plan.projects.iter().map(|p| p.key.name.clone()).collect();
    let mut d = Dialog::confirm(
        format!("Bulk {word} ({n} {what})"),
        body,
        DialogAction::Bulk(Box::new(plan)),
    )
    .with_names(names);
    if flags {
        d = d
            .with_checkbox("remove volumes (-v)")
            .with_checkbox("remove images (--rmi local)");
    }
    d
}

/// Compose view keys while bulk mode is on.
pub fn on_key(app: &mut App, k: KeyEvent) -> Option<Effect> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let (verb, flags) = match k.code {
        KeyCode::Char('d') if ctrl => (Verb::Forget, false),
        _ if ctrl => return None,
        KeyCode::Char('u') => (Verb::Up, false),
        KeyCode::Char('d') => (Verb::Down, true),
        KeyCode::Char('D') => (Verb::Down, false),
        KeyCode::Char('R') => (Verb::Recreate, false),
        KeyCode::Char('r') => (Verb::Restart, false),
        KeyCode::Char('x') => (Verb::StartStop, false),
        KeyCode::Char('p') => (Verb::Pull, false),
        KeyCode::Char('b') => (Verb::Build, false),
        _ => return None,
    };
    match plan(app, verb) {
        Ok(p) => app.mode = Mode::Dialog(dialog(p, flags)),
        Err(e) => app.set_status(e, true),
    }
    Some(Effect::None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bulk(n: usize, limit: usize) -> Bulk {
        Bulk {
            verb: Verb::Restart,
            endpoint: None,
            items: (0..n)
                .map(|i| Item {
                    name: format!("p{i}"),
                    work: Work::Api(Action::ProjectRestart {
                        name: format!("p{i}"),
                        ids: vec![],
                    }),
                    state: ItemState::Queued,
                    output: None,
                })
                .collect(),
            limit,
            totals_hidden: false,
        }
    }

    /// Start what may start, giving item i output panel 100 + i.
    fn start(b: &mut Bulk) -> Vec<usize> {
        let started = b.start_next();
        for &i in &started {
            b.items[i].output = Some(100 + i);
        }
        started
    }

    #[test]
    fn start_next_respects_the_limit() {
        let mut b = bulk(10, 4);
        assert_eq!(start(&mut b), vec![0, 1, 2, 3]);
        assert_eq!(start(&mut b), Vec::<usize>::new());
        assert!(b.finish(101, &Ok(())));
        assert_eq!(start(&mut b), vec![4]);
        assert_eq!(b.items[1].state, ItemState::Done);
    }

    #[test]
    fn finish_ignores_outputs_that_are_not_ours() {
        let mut b = bulk(2, 2);
        start(&mut b);
        assert!(!b.finish(7, &Ok(())));
        assert!(b.finish(100, &Ok(())));
        assert!(!b.finish(100, &Ok(())), "already finished");
    }

    #[test]
    fn cancel_drains_the_queue_only() {
        let mut b = bulk(5, 2);
        start(&mut b);
        assert_eq!(b.cancel(), 3);
        let states: Vec<_> = b.items.iter().map(|i| i.state.clone()).collect();
        assert_eq!(
            states,
            vec![
                ItemState::Running,
                ItemState::Running,
                ItemState::Cancelled,
                ItemState::Cancelled,
                ItemState::Cancelled
            ]
        );
        assert!(b.is_running(), "the two running ones still finish");
        assert_eq!(start(&mut b), Vec::<usize>::new(), "nothing new starts");
        b.finish(100, &Ok(()));
        b.finish(101, &Ok(()));
        assert!(!b.is_running());
    }

    #[test]
    fn failed_item_frees_a_slot() {
        let mut b = bulk(3, 1);
        start(&mut b);
        b.finish(100, &Err("exit code 1".into()));
        assert_eq!(b.items[0].state, ItemState::Failed("exit code 1".into()));
        assert_eq!(start(&mut b), vec![1]);
    }

    #[test]
    fn totals_count_each_state() {
        let mut b = bulk(6, 3);
        start(&mut b);
        b.finish(100, &Ok(()));
        b.finish(101, &Err("x".into()));
        start(&mut b); // starts 3, 4
        b.cancel(); // 5
        assert_eq!(
            b.totals(),
            Totals {
                done: 1,
                failed: 1,
                running: 3,
                queued: 0,
                cancelled: 1
            }
        );
    }

    #[test]
    fn clear_mark_resets_failed_and_cancelled_only() {
        let mut b = bulk(3, 1);
        start(&mut b);
        b.finish(100, &Err("x".into()));
        start(&mut b); // p1 running
        b.cancel(); // p2 cancelled
        b.clear_mark("p0");
        b.clear_mark("p1");
        b.clear_mark("p2");
        assert_eq!(b.state_of("p0"), Some(&ItemState::Done));
        assert_eq!(b.state_of("p1"), Some(&ItemState::Running));
        assert_eq!(b.state_of("p2"), Some(&ItemState::Done));
        assert_eq!(b.state_of("nope"), None);
    }

    #[test]
    fn verbs_split_into_two_limits() {
        for v in [Verb::Down, Verb::Forget, Verb::Restart, Verb::StartStop] {
            assert!(v.is_stop_class(), "{v:?}");
        }
        for v in [Verb::Up, Verb::Recreate, Verb::Pull, Verb::Build] {
            assert!(!v.is_stop_class(), "{v:?}");
        }
        assert_eq!(Verb::StartStop.word(), "start/stop");
    }
}
