use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::config::Config;
use crate::docker::actions::Action;
use crate::docker::actions::ComposeOp;
use crate::store::compose::{L_PROJECT, L_SERVICE, Project, ProjectKey, derive_projects};
use crate::store::remembered::Remembered;
use crate::store::{ConnState, Kind, Store, StoreUpdate};
use crate::ui::chrome;
use crate::ui::command::{Command, completions, parse_command};
use crate::ui::keys;
use crate::ui::table::{ListRow, filter_rows, render_table};
pub use crate::ui::views::dialog::{Dialog, DialogAction, DialogOutcome};
use crate::ui::views::events::{ContainerEvent, EventLog};
use crate::ui::views::logs::{LogBuffer, LogLine, LogsState};
use crate::ui::views::output::OutputPanel;
use crate::ui::views::text::{self, TextState};
use crate::ui::views::{self, help};

const STATUS_TTL: Duration = Duration::from_secs(5);
/// Remembered projects are written at most this often.
const SAVE_EVERY: Duration = Duration::from_secs(5);

/// Whether the host's `docker compose` can be used.
#[derive(Debug, Clone, PartialEq)]
pub enum ComposeAvail {
    Detecting,
    Ready,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Containers { project: Option<ProjectKey> },
    Compose,
    Images,
    Volumes,
    Networks,
    Contexts,
}

impl ViewKind {
    pub fn from_name(s: &str) -> Option<Self> {
        match parse_command(s)? {
            Command::View(v) => Some(v),
            Command::Prune => None,
        }
    }

    pub fn title(&self) -> String {
        match self {
            ViewKind::Containers { project: None } => "containers".into(),
            ViewKind::Containers { project: Some(p) } => format!("containers ({})", p.name),
            ViewKind::Compose => "compose".into(),
            ViewKind::Images => "images".into(),
            ViewKind::Volumes => "volumes".into(),
            ViewKind::Networks => "networks".into(),
            ViewKind::Contexts => "contexts".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LogTarget {
    Container(String),
    Project(ProjectKey),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Screen {
    List(ViewKind),
    ContainerDetail { id: String, raw: bool },
    Detail { kind: Kind, id: String },
    Logs(LogTarget),
    Output(usize),
    Help,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Normal,
    Command(String),
    Filter(String),
    Dialog(Dialog),
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    None,
    Quit,
    Dispatch(Action),
    OpenShell(String),
    SwitchContext(String),
}

#[derive(Debug, Clone)]
pub struct Status {
    pub text: String,
    pub error: bool,
    pub at: Instant,
}

#[derive(Debug, Clone, Default)]
pub struct EngineInfo {
    pub context: Option<String>,
    pub host: String,
    pub version: Option<String>,
    /// The full endpoint (set by the main loop); bulk actions pin it when confirmed.
    pub endpoint: Option<crate::docker::endpoint::Endpoint>,
}

/// What a detail screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DetailKey {
    Container(String),
    Image(String),
    Volume(String),
    Network(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DetailResult {
    Loading,
    Loaded {
        summary: crate::ui::views::container_detail::Summary,
        raw: String,
    },
    Gone,
    Failed(String),
}

/// Work the UI wants done; drained by the main loop after each event.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Inspect(DetailKey),
    /// Stream logs of these containers (id, service prefix).
    StartLogs {
        generation: u64,
        ids: Vec<(String, Option<String>)>,
        tail: usize,
    },
    StopLogs,
    /// Stream the events of container `id` for its detail page.
    StartEvents {
        generation: u64,
        id: String,
    },
    StopEvents,
    /// Run a Compose CLI command, streaming into `outputs[output]`.
    Compose {
        output: usize,
        op: ComposeOp,
        project: Project,
    },
    SaveRemembered(Remembered, PathBuf),
    /// `docker pull <image>`, streaming into `outputs[output]`.
    Pull {
        output: usize,
        image: String,
    },
    /// Re-read the Docker contexts (each time the contexts view opens).
    ListContexts,
    /// Fetch `/system/df` for the prune preview.
    LoadDiskUsage,
    /// One project of a bulk action, against the engine it was confirmed on, reporting to
    /// `outputs[output]` (its `OutputDone` says it finished).
    BulkRun {
        output: usize,
        endpoint: crate::docker::endpoint::Endpoint,
        work: crate::ui::bulk::Work,
    },
}

/// The live events of the container detail page that is open.
#[derive(Debug)]
pub struct EventsState {
    pub id: String,
    pub generation: u64,
    pub log: EventLog,
}

pub fn detail_key(s: &Screen) -> Option<DetailKey> {
    match s {
        Screen::ContainerDetail { id, .. } => Some(DetailKey::Container(id.clone())),
        Screen::Detail {
            kind: Kind::Container,
            id,
        } => Some(DetailKey::Container(id.clone())),
        Screen::Detail {
            kind: Kind::Image,
            id,
        } => Some(DetailKey::Image(id.clone())),
        Screen::Detail {
            kind: Kind::Volume,
            id,
        } => Some(DetailKey::Volume(id.clone())),
        Screen::Detail {
            kind: Kind::Network,
            id,
        } => Some(DetailKey::Network(id.clone())),
        _ => None,
    }
}

/// Messages from background tasks other than store updates.
#[derive(Debug)]
pub enum AppMsg {
    Status {
        text: String,
        error: bool,
    },
    /// (host, version): ignored if the session has moved to another host since.
    EngineVersion(String, String),
    Action(crate::docker::actions::ActionResult),
    Detail(DetailKey, DetailResult),
    Log(u64, LogLine),
    /// Result of probing for a shell; handled by the main loop (it owns the terminal).
    ShellPicked {
        id: String,
        shell: Result<String, String>,
    },
    /// Result of `docker compose` detection; the main loop keeps the `Compose`.
    ComposeDetected(Result<d9s_compose::Compose, String>),
    Output(usize, String),
    OutputDone(usize, Result<(), String>),
    Contexts(Result<Vec<crate::docker::endpoint::ContextInfo>, String>),
    /// Disk usage for `:prune` (`None`: sizes unavailable).
    DiskUsage(Option<crate::docker::df::DiskUsage>),
    /// An event of the open container page's stream (generation, event or stream error).
    ContainerEvent(
        u64,
        Result<crate::ui::views::events::ContainerEvent, String>,
    ),
}

/// `first` plus whatever else is already queued, up to `max` messages, so a flood of log lines
/// is applied in one go and drawn once.
pub fn recv_batch(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<AppMsg>,
    first: AppMsg,
    max: usize,
) -> Vec<AppMsg> {
    let mut v = vec![first];
    while v.len() < max {
        match rx.try_recv() {
            Ok(m) => v.push(m),
            Err(_) => break,
        }
    }
    v
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub struct App {
    pub config: Config,
    pub nav: Vec<Screen>,
    pub mode: Mode,
    pub filters: HashMap<ViewKind, String>,
    pub selected: HashMap<ViewKind, usize>,
    /// Id of the selected row per view: rows update live, so the cursor follows the row, and
    /// `selected` is only the fallback when that row is gone.
    selected_ids: HashMap<ViewKind, String>,
    pub status: Option<Status>,
    pub store: Store,
    pub engine: EngineInfo,
    pub dirty: bool,
    /// Unix time used for ages; refreshed every tick.
    pub now: i64,
    pub details: HashMap<DetailKey, DetailResult>,
    pub requests: Vec<Request>,
    /// Scroll/search state of the current text screen (reset on navigation).
    pub text: TextState,
    /// Raw JSON toggle for image/volume/network details.
    pub raw_detail: bool,
    pub logs: Option<LogsState>,
    log_generation: u64,
    /// The event stream of the topmost container detail page on the stack.
    pub events: Option<EventsState>,
    events_generation: u64,
    pub compose: ComposeAvail,
    pub remembered: Remembered,
    /// Where remembered projects are saved; `None` disables saving (tests).
    pub remembered_path: Option<PathBuf>,
    remembered_dirty: bool,
    /// Containers changed since projects were last compared with the remembered ones.
    projects_stale: bool,
    last_save: Option<Instant>,
    /// Used to mark remembered projects whose compose file is gone (stubbed in tests).
    pub file_exists: fn(&Path) -> bool,
    pub outputs: Vec<OutputPanel>,
    pub contexts: Vec<crate::docker::endpoint::ContextInfo>,
    /// Running containers on screen after the last render; the main loop streams their stats.
    pub visible_running: Vec<String>,
    /// Compose actions apply to every filtered project (`ctrl+b`).
    pub bulk_mode: bool,
    /// The running or last bulk action (its ✗ marks stay until the next one).
    pub bulk: Option<crate::ui::bulk::Bulk>,
    /// Latest output panel per project (`o`).
    pub last_output: HashMap<ProjectKey, usize>,
}

impl App {
    pub fn new(config: &Config) -> Self {
        let start = ViewKind::from_name(&config.default_view)
            .unwrap_or(ViewKind::Containers { project: None });
        Self {
            config: config.clone(),
            nav: vec![Screen::List(start)],
            mode: Mode::Normal,
            filters: HashMap::new(),
            selected: HashMap::new(),
            selected_ids: HashMap::new(),
            status: None,
            store: Store::default(),
            engine: EngineInfo::default(),
            dirty: true,
            now: unix_now(),
            details: HashMap::new(),
            requests: Vec::new(),
            text: TextState::default(),
            raw_detail: false,
            logs: None,
            log_generation: 0,
            events: None,
            events_generation: 0,
            compose: ComposeAvail::Detecting,
            remembered: Remembered::default(),
            remembered_path: None,
            remembered_dirty: false,
            projects_stale: false,
            last_save: None,
            file_exists: |p| p.exists(),
            outputs: Vec::new(),
            contexts: Vec::new(),
            visible_running: Vec::new(),
            bulk_mode: false,
            bulk: None,
            last_output: HashMap::new(),
        }
        .with_initial_requests()
    }

    fn with_initial_requests(mut self) -> Self {
        if self.current_view() == Some(&ViewKind::Contexts) {
            self.requests.push(Request::ListContexts);
        }
        self
    }

    pub fn screen(&self) -> &Screen {
        self.nav.last().expect("nav is never empty")
    }

    pub fn push(&mut self, s: Screen) {
        if let Some(k) = detail_key(&s) {
            self.details.insert(k.clone(), DetailResult::Loading);
            self.requests.push(Request::Inspect(k));
        }
        if let Screen::Logs(target) = &s {
            self.open_logs(target.clone());
        }
        self.nav.push(s);
        self.sync_events();
        self.text = TextState::default();
        self.dirty = true;
    }

    /// Keep one event stream, for the topmost container detail page on the stack (none if
    /// there is no such page). Toggling raw JSON keeps the stream; a different container
    /// restarts it under a new generation, so late events of the old one are ignored.
    fn sync_events(&mut self) {
        let want = self.nav.iter().rev().find_map(|s| match detail_key(s) {
            Some(DetailKey::Container(id)) => Some(id),
            _ => None,
        });
        if want.as_deref() == self.events.as_ref().map(|e| e.id.as_str()) {
            return;
        }
        if self.events.take().is_some() {
            self.requests.push(Request::StopEvents);
        }
        if let Some(id) = want {
            self.events_generation += 1;
            self.requests.push(Request::StartEvents {
                generation: self.events_generation,
                id: id.clone(),
            });
            self.events = Some(EventsState {
                id,
                generation: self.events_generation,
                log: EventLog::default(),
            });
        }
    }

    pub fn on_container_event(&mut self, generation: u64, r: Result<ContainerEvent, String>) {
        if let Some(st) = self
            .events
            .as_mut()
            .filter(|st| st.generation == generation)
        {
            match r {
                Ok(e) => st.log.push(e),
                Err(e) => st.log.error = Some(e),
            }
            self.dirty = true;
        }
    }

    fn open_logs(&mut self, target: LogTarget) {
        if self.logs.is_some() {
            self.requests.push(Request::StopLogs);
        }
        self.log_generation += 1;
        let ids: Vec<(String, Option<String>)> = match &target {
            LogTarget::Container(id) => vec![(id.clone(), None)],
            LogTarget::Project(key) => self
                .store
                .containers
                .values()
                .filter(|c| c.labels.get(L_PROJECT) == Some(&key.name))
                .map(|c| {
                    (
                        c.id.clone(),
                        Some(
                            c.labels
                                .get(L_SERVICE)
                                .cloned()
                                .unwrap_or_else(|| c.name.clone()),
                        ),
                    )
                })
                .collect(),
        };
        self.requests.push(Request::StartLogs {
            generation: self.log_generation,
            ids,
            tail: self.config.log_tail,
        });
        self.logs = Some(LogsState {
            target,
            generation: self.log_generation,
            buf: LogBuffer::default(),
            follow: true,
            timestamps: false,
        });
    }

    fn close_logs_if_unused(&mut self) {
        if self.logs.is_some() && !self.nav.iter().any(|s| matches!(s, Screen::Logs(_))) {
            self.logs = None;
            self.requests.push(Request::StopLogs);
        }
    }

    pub fn on_log(&mut self, generation: u64, line: LogLine) {
        if let Some(st) = self.logs.as_mut().filter(|st| st.generation == generation) {
            st.buf.push(line);
            self.dirty = true;
        }
    }

    pub fn pop(&mut self) {
        if self.nav.len() > 1 {
            if let Some(k) = detail_key(self.screen())
                && !self.nav[..self.nav.len() - 1]
                    .iter()
                    .any(|s| detail_key(s).as_ref() == Some(&k))
            {
                self.details.remove(&k);
            }
            self.nav.pop();
            self.close_logs_if_unused();
            self.sync_events();
            self.text = TextState::default();
            self.dirty = true;
        }
    }

    /// Compose projects of the current engine: from labels, plus remembered ones.
    pub fn projects(&self) -> Vec<Project> {
        derive_projects(
            &self.engine.host,
            &self.store.containers,
            &self.remembered,
            self.file_exists,
        )
    }

    pub fn project(&self, name: &str) -> Option<Project> {
        self.projects().into_iter().find(|p| p.key.name == name)
    }

    /// Start a Compose CLI command and show its output.
    /// Run a Compose CLI command for `project`. Saved compose files (and the project folder)
    /// that no longer exist are left out, as `docker compose` run in the folder would do,
    /// instead of passing a `-f` that makes the whole command fail; each is noted in the output.
    pub fn run_compose(&mut self, op: ComposeOp, project: Project) {
        let output = self.open_output(format!("compose {} {}", op.verb(), project.key.name));
        self.last_output.insert(project.key.clone(), output);
        let (project, notes) = self.prune_missing(project);
        for n in notes {
            self.outputs[output].push(n);
        }
        self.requests.push(Request::Compose {
            output,
            op,
            project,
        });
    }

    /// `project` without saved compose files (or folder) that no longer exist, and a note for
    /// each file left out.
    fn prune_missing(&self, mut project: Project) -> (Project, Vec<String>) {
        let exists = self.file_exists;
        let (kept, missing): (Vec<_>, Vec<_>) =
            project.config_files.into_iter().partition(|f| exists(f));
        project.config_files = kept;
        let notes = missing
            .iter()
            .map(|f| format!("skipping missing compose file {}", f.display()))
            .collect();
        if !project.working_dir.as_os_str().is_empty() && !exists(&project.working_dir) {
            project.working_dir = Default::default();
        }
        (project, notes)
    }

    /// Start a confirmed bulk action: forget at once, anything else queued under its limit
    /// against the engine active now.
    pub fn start_bulk(&mut self, plan: crate::ui::bulk::Plan, volumes: bool, rmi: bool) {
        use crate::ui::bulk::{Bulk, Item, ItemState, Verb, Work};
        let verb = plan.verb;
        if verb == Verb::Forget {
            let keys: Vec<_> = plan.projects.into_iter().map(|p| p.key).collect();
            self.forget_projects(&keys);
            self.bulk = None;
            return;
        }
        let Some(endpoint) = self.engine.endpoint.clone() else {
            return self.set_status("not connected to a Docker engine", true);
        };
        let items = plan
            .projects
            .into_iter()
            .map(|p| {
                let work = match verb {
                    Verb::Down => Work::Compose(
                        ComposeOp::Down(views::down_options(volumes, rmi)),
                        p.clone(),
                    ),
                    Verb::Up => Work::Compose(ComposeOp::Up, p.clone()),
                    Verb::Recreate => Work::Compose(ComposeOp::Recreate, p.clone()),
                    Verb::Pull => Work::Compose(ComposeOp::Pull, p.clone()),
                    Verb::Build => Work::Compose(ComposeOp::Build, p.clone()),
                    Verb::Restart => Work::Api(crate::docker::actions::Action::ProjectRestart {
                        name: p.key.name.clone(),
                        ids: p.container_ids.clone(),
                    }),
                    Verb::StartStop => Work::Api(views::compose::start_or_stop(self, &p)),
                    Verb::Forget => unreachable!("handled above"),
                };
                Item {
                    name: p.key.name.clone(),
                    key: p.key,
                    work,
                    state: ItemState::Queued,
                    output: None,
                }
            })
            .collect();
        let limit = if verb.is_stop_class() {
            self.config.bulk_limit_stop
        } else {
            self.config.bulk_limit_start
        };
        self.bulk = Some(Bulk {
            verb,
            endpoint: Some(endpoint),
            items,
            limit: limit.max(1),
        });
        self.pump_bulk();
    }

    /// Start whatever the running bulk action's limit allows.
    pub fn pump_bulk(&mut self) {
        use crate::ui::bulk::Work;
        let Some(mut b) = self.bulk.take() else {
            return;
        };
        if let Some(endpoint) = b.endpoint.clone() {
            for i in b.start_next() {
                let name = b.items[i].name.clone();
                let key = b.items[i].key.clone();
                let (title, work, notes) = match b.items[i].work.clone() {
                    Work::Compose(op, p) => {
                        let (p, notes) = self.prune_missing(p);
                        (
                            format!("compose {} {name}", op.verb()),
                            Work::Compose(op, p),
                            notes,
                        )
                    }
                    w @ Work::Api(_) => (format!("{} {name}", b.verb.word()), w, vec![]),
                };
                let output = self.new_output(title);
                for n in notes {
                    self.outputs[output].push(n);
                }
                b.items[i].output = Some(output);
                self.last_output.insert(key, output);
                self.requests.push(Request::BulkRun {
                    output,
                    endpoint: endpoint.clone(),
                    work,
                });
            }
        }
        self.bulk = Some(b);
    }

    pub fn forget_projects(&mut self, keys: &[ProjectKey]) {
        for k in keys {
            self.remembered.forget(k);
        }
        self.remembered_dirty = true;
        self.last_save = None;
        self.maybe_save();
        self.set_status(format!("forgot {} projects", keys.len()), false);
    }

    /// Re-pull an image with the docker CLI and show its output.
    pub fn run_pull(&mut self, image: String) {
        let output = self.open_output(format!("pull {image}"));
        self.requests.push(Request::Pull { output, image });
    }

    /// A new output panel, not shown.
    fn new_output(&mut self, title: String) -> usize {
        self.outputs.push(OutputPanel::new(title));
        self.outputs.len() - 1
    }

    fn open_output(&mut self, title: String) -> usize {
        let output = self.new_output(title);
        self.push(Screen::Output(output));
        self.text.follow = true;
        output
    }

    pub fn forget_project(&mut self, key: &ProjectKey) {
        self.remembered.forget(key);
        self.remembered_dirty = true;
        self.last_save = None;
        self.maybe_save();
        self.set_status(format!("forgot {}", key.name), false);
    }

    /// Queue a save of remembered projects if something changed, at most every 5 s.
    fn maybe_save(&mut self) {
        let Some(path) = &self.remembered_path else {
            return;
        };
        if self.remembered_dirty && self.last_save.is_none_or(|t| t.elapsed() >= SAVE_EVERY) {
            self.requests.push(Request::SaveRemembered(
                self.remembered.clone(),
                path.clone(),
            ));
            self.remembered_dirty = false;
            self.last_save = Some(Instant::now());
        }
    }

    /// A new session is connected: drop everything from the old engine.
    pub fn on_switched(&mut self, context: Option<String>, host: String) {
        self.store.apply(StoreUpdate::Clear);
        let name = context.clone().unwrap_or_else(|| host.clone());
        self.engine = EngineInfo {
            context,
            host,
            version: None,
            endpoint: None,
        };
        let start = ViewKind::from_name(&self.config.default_view)
            .unwrap_or(ViewKind::Containers { project: None });
        self.goto(start);
        self.filters.clear();
        self.selected.clear();
        self.selected_ids.clear();
        self.set_bulk_mode(false);
        self.set_status(format!("switched to {name}"), false);
    }

    /// Turning bulk mode off clears a finished bulk action's states from the list; a running
    /// one keeps showing its progress until it finishes.
    pub fn set_bulk_mode(&mut self, on: bool) {
        self.bulk_mode = on;
        if !on && self.bulk.as_ref().is_some_and(|b| !b.is_running()) {
            self.bulk = None;
        }
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// Replace the whole stack with one list view (`:` commands, context switch).
    pub fn goto(&mut self, v: ViewKind) {
        if v == ViewKind::Contexts {
            self.requests.push(Request::ListContexts);
        }
        if v != ViewKind::Compose {
            self.set_bulk_mode(false);
        }
        self.nav = vec![Screen::List(v)];
        self.close_logs_if_unused();
        self.sync_events();
        self.details.clear();
        self.text = TextState::default();
        self.dirty = true;
    }

    pub fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some(Status {
            text: text.into(),
            error,
            at: Instant::now(),
        });
        self.dirty = true;
    }

    pub fn filter_of(&self, v: &ViewKind) -> &str {
        self.filters.get(v).map(String::as_str).unwrap_or("")
    }

    pub fn current_view(&self) -> Option<&ViewKind> {
        match self.screen() {
            Screen::List(v) => Some(v),
            _ => None,
        }
    }

    /// The filtered rows of a list view.
    pub fn visible_rows(&self, v: &ViewKind) -> Vec<ListRow> {
        filter_rows(views::list_spec(self, v).rows, self.filter_of(v))
    }

    /// Select row `index` of view `v` (forgetting which row was selected before).
    pub fn select(&mut self, v: ViewKind, index: usize) {
        self.selected_ids.remove(&v);
        self.selected.insert(v, index);
    }

    /// Index of the selected row within `rows`: the remembered row if still present, else the
    /// remembered position clamped to the list.
    fn selection_in(&self, v: &ViewKind, rows: &[ListRow]) -> usize {
        self.selected_ids
            .get(v)
            .and_then(|id| rows.iter().position(|r| &r.id == id))
            .unwrap_or_else(|| self.selected.get(v).copied().unwrap_or(0))
            .min(rows.len().saturating_sub(1))
    }

    fn set_selection(&mut self, v: &ViewKind, rows: &[ListRow], index: usize) {
        self.selected.insert(v.clone(), index);
        match rows.get(index) {
            Some(r) => self.selected_ids.insert(v.clone(), r.id.clone()),
            None => self.selected_ids.remove(v),
        };
    }

    /// Id of the selected row in the current list view.
    pub fn selected_id(&self) -> Option<String> {
        let v = self.current_view()?;
        let rows = self.visible_rows(v);
        rows.get(self.selection_in(v, &rows)).map(|r| r.id.clone())
    }

    pub fn on_update(&mut self, u: StoreUpdate) {
        match &u {
            StoreUpdate::UpsertContainer(row) => {
                let k = DetailKey::Container(row.id.clone());
                if matches!(self.details.get(&k), Some(DetailResult::Loaded { .. })) {
                    self.requests.push(Request::Inspect(k));
                }
            }
            StoreUpdate::RemoveContainer(id) => {
                if let Some(st) = self
                    .logs
                    .as_mut()
                    .filter(|st| st.target == LogTarget::Container(id.clone()))
                {
                    st.buf.push(LogLine {
                        prefix: None,
                        stderr: true,
                        ts: None,
                        text: "— container no longer exists —".into(),
                    });
                }
                let k = DetailKey::Container(id.clone());
                if self.details.contains_key(&k) {
                    self.details.insert(k, DetailResult::Gone);
                }
            }
            _ => {}
        }
        let containers_changed = matches!(
            u,
            StoreUpdate::ReplaceContainers(_)
                | StoreUpdate::UpsertContainer(_)
                | StoreUpdate::RemoveContainer(_)
        );
        self.store.apply(u);
        self.projects_stale |= containers_changed;
        self.dirty = true;
    }

    /// Work done once per batch of store updates rather than per update: deriving the Compose
    /// projects costs O(containers), and a burst of events would otherwise repeat it each time.
    pub fn after_updates(&mut self) {
        if std::mem::take(&mut self.projects_stale) {
            let projects = self.projects();
            if self.remembered.observe(&projects, self.now) {
                self.remembered_dirty = true;
                self.maybe_save();
            }
        }
    }

    pub fn on_msg(&mut self, m: AppMsg) {
        match m {
            AppMsg::Status { text, error } => self.set_status(text, error),
            AppMsg::Action(crate::docker::actions::ActionResult::Done(m)) => {
                self.set_status(m, false)
            }
            AppMsg::Action(crate::docker::actions::ActionResult::Failed(m)) => {
                self.set_status(m, true)
            }
            AppMsg::Detail(k, r) => {
                if let Some(slot) = self.details.get_mut(&k) {
                    *slot = r;
                    self.dirty = true;
                }
            }
            AppMsg::Log(g, l) => self.on_log(g, l),
            AppMsg::ContainerEvent(g, r) => self.on_container_event(g, r),
            AppMsg::ShellPicked { shell: Err(e), .. } => self.set_status(e, true),
            AppMsg::ShellPicked { shell: Ok(_), .. } => {}
            AppMsg::ComposeDetected(r) => {
                self.compose = match r {
                    Ok(_) => ComposeAvail::Ready,
                    Err(e) => ComposeAvail::Unavailable(e),
                };
            }
            AppMsg::DiskUsage(df) => {
                if self.mode == Mode::Normal {
                    self.status = None;
                    self.mode = Mode::Dialog(views::prune::dialog(&self.store, df));
                }
            }
            AppMsg::Contexts(Ok(c)) => {
                self.contexts = c;
                self.dirty = true;
            }
            AppMsg::Contexts(Err(e)) => self.set_status(format!("reading contexts: {e}"), true),
            AppMsg::Output(i, line) => {
                if let Some(p) = self.outputs.get_mut(i) {
                    p.push(line);
                    self.dirty = true;
                }
            }
            AppMsg::OutputDone(i, r) if self.bulk.as_mut().is_some_and(|b| b.finish(i, &r)) => {
                if let Some(p) = self.outputs.get_mut(i) {
                    p.finish(&r);
                }
                self.pump_bulk();
                if let Some(b) = self.bulk.as_ref().filter(|b| !b.is_running()) {
                    let t = b.totals();
                    let mut msg = format!(
                        "bulk {}: {} done, {} failed",
                        b.verb.word(),
                        t.done,
                        t.failed
                    );
                    if t.cancelled > 0 {
                        msg.push_str(&format!(", {} cancelled", t.cancelled));
                    }
                    self.set_status(msg, t.failed > 0);
                    if !self.bulk_mode {
                        self.bulk = None;
                    }
                }
                self.dirty = true;
            }
            AppMsg::OutputDone(i, r) => {
                let viewing = self.screen() == &Screen::Output(i);
                if let Some(p) = self.outputs.get_mut(i) {
                    p.finish(&r);
                    if !viewing {
                        let msg = match &r {
                            Ok(()) => format!("{}: done", p.title),
                            Err(e) => format!("{}: failed ({e})", p.title),
                        };
                        self.set_status(msg, r.is_err());
                    }
                    self.dirty = true;
                }
            }
            AppMsg::EngineVersion(host, _) if host != self.engine.host => {}
            AppMsg::EngineVersion(_, v) => {
                self.engine.version = Some(v);
                self.dirty = true;
            }
        }
    }

    /// Called about once a second: expire the status line, refresh relative times.
    pub fn on_tick(&mut self) {
        self.now = unix_now();
        if self
            .status
            .as_ref()
            .is_some_and(|s| s.at.elapsed() > STATUS_TTL)
        {
            self.status = None;
        }
        self.maybe_save();
        self.dirty = true;
    }

    pub fn handle_key(&mut self, k: KeyEvent) -> Effect {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            let asking =
                matches!(&self.mode, Mode::Dialog(d) if d.on_confirm == DialogAction::Quit);
            match self.bulk.as_ref().filter(|b| b.is_running()) {
                Some(b) if !asking => {
                    let t = b.totals();
                    self.mode = Mode::Dialog(Dialog::confirm(
                        "Quit",
                        vec![format!(
                            "A bulk {} is still running ({} running, {} queued). Quit anyway?",
                            b.verb.word(),
                            t.running,
                            t.queued
                        )],
                        DialogAction::Quit,
                    ));
                    self.dirty = true;
                    return Effect::None;
                }
                _ => return Effect::Quit,
            }
        }
        self.dirty = true;
        // ctrl+<letter> is never text: keep the prompt as it is
        if matches!(self.mode, Mode::Command(_) | Mode::Filter(_))
            && k.modifiers.contains(KeyModifiers::CONTROL)
            && !k.modifiers.contains(KeyModifiers::ALT) // AltGr on Windows: real characters
            && matches!(k.code, KeyCode::Char(_))
        {
            return Effect::None;
        }
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Command(buf) => self.key_command(buf, k),
            Mode::Filter(buf) => self.key_filter(buf, k),
            Mode::Dialog(mut d) => match d.handle_key(k) {
                DialogOutcome::Pending => {
                    views::prune::refresh(&self.store, &mut d);
                    self.mode = Mode::Dialog(d);
                    Effect::None
                }
                DialogOutcome::Cancelled => Effect::None,
                DialogOutcome::Confirmed => self.confirm_dialog(d),
            },
            Mode::Normal => self.key_normal(k),
        }
    }

    fn confirm_dialog(&mut self, d: Dialog) -> Effect {
        match views::dialog_effect(self, d) {
            Some(e) => e,
            None => Effect::None,
        }
    }

    fn key_command(&mut self, mut buf: String, k: KeyEvent) -> Effect {
        match k.code {
            KeyCode::Esc => {}
            KeyCode::Enter => match parse_command(&buf) {
                Some(Command::View(v)) => self.goto(v),
                Some(Command::Prune) => return views::open_prune(self),
                None if buf.trim().is_empty() => {}
                None => self.set_status(format!("unknown command: {}", buf.trim()), true),
            },
            KeyCode::Tab => {
                let c = completions(&buf);
                if let Some(first) = c.first() {
                    buf = first.to_string();
                }
                self.mode = Mode::Command(buf);
            }
            KeyCode::Backspace => {
                buf.pop();
                self.mode = Mode::Command(buf);
            }
            KeyCode::Char(c) => {
                buf.push(c);
                self.mode = Mode::Command(buf);
            }
            _ => self.mode = Mode::Command(buf),
        }
        Effect::None
    }

    fn key_filter(&mut self, mut buf: String, k: KeyEvent) -> Effect {
        let Some(v) = self.current_view().cloned() else {
            return self.key_search(buf, k);
        };
        match k.code {
            KeyCode::Esc => {
                self.filters.remove(&v);
                return Effect::None;
            }
            KeyCode::Enter => return Effect::None,
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
        self.filters.insert(v.clone(), buf.clone());
        self.select(v, 0);
        self.mode = Mode::Filter(buf);
        Effect::None
    }

    fn key_search(&mut self, mut buf: String, k: KeyEvent) -> Effect {
        match k.code {
            KeyCode::Esc => {
                self.text.search.clear();
                return Effect::None;
            }
            KeyCode::Enter => {
                self.text.search = buf;
                self.jump_to_match(true, false);
                return Effect::None;
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
        self.text.search = buf.clone();
        self.mode = Mode::Filter(buf);
        Effect::None
    }

    /// Scroll the current text screen to the next/previous search match.
    fn jump_to_match(&mut self, forward: bool, skip_current: bool) {
        let screen = self.screen().clone();
        let Some(lines) = views::text_lines(self, &screen) else {
            return;
        };
        let plain: Vec<String> = lines.iter().map(text::plain).collect();
        let cur = self.text.scroll.min(plain.len().saturating_sub(1));
        let from = match (skip_current, forward) {
            (false, _) => cur,
            (true, true) => cur + 1,
            (true, false) => cur + plain.len().saturating_sub(1),
        };
        match text::find(
            &plain,
            from % plain.len().max(1),
            &self.text.search,
            forward,
        ) {
            Some(i) => self.text.scroll = i,
            None if !self.text.search.is_empty() => {
                self.set_status(format!("not found: {}", self.text.search), true)
            }
            None => {}
        }
    }

    /// Scrolling and search keys on text screens. Returns true if handled.
    fn key_text(&mut self, k: KeyEvent) -> bool {
        let st = &mut self.text;
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => {
                st.follow = false;
                st.scroll = st.scroll.min(usize::MAX - 1).saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => st.scroll = st.scroll.saturating_add(1),
            KeyCode::PageUp => {
                st.follow = false;
                st.scroll = st.scroll.saturating_sub(20)
            }
            KeyCode::PageDown => st.scroll = st.scroll.saturating_add(20),
            KeyCode::Home | KeyCode::Char('g') => {
                st.follow = false;
                st.scroll = 0
            }
            KeyCode::End | KeyCode::Char('G') => {
                st.follow = true;
                st.scroll = usize::MAX
            }
            KeyCode::Char('/') => self.mode = Mode::Filter(self.text.search.clone()),
            KeyCode::Char('n') => self.jump_to_match(true, true),
            KeyCode::Char('N') => self.jump_to_match(false, true),
            _ => return false,
        }
        true
    }

    fn key_normal(&mut self, k: KeyEvent) -> Effect {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('b') {
            if crate::ui::bulk::cancellable(self)
                && let Some(b) = self.bulk.as_mut()
            {
                let n = b.cancel();
                let word = b.verb.word();
                self.set_status(format!("bulk {word} cancelled: {n} not started"), false);
            } else if self.screen() == &Screen::List(ViewKind::Compose) {
                let on = !self.bulk_mode;
                self.set_bulk_mode(on);
            } else {
                self.set_status("bulk mode works in the compose view", true);
            }
            return Effect::None;
        }
        match k.code {
            KeyCode::Char(':') => {
                self.mode = Mode::Command(String::new());
                return Effect::None;
            }
            KeyCode::Char('?') => {
                if self.screen() != &Screen::Help {
                    self.push(Screen::Help);
                }
                return Effect::None;
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                if let Some(v) = self.current_view().cloned()
                    && k.code == KeyCode::Esc
                    && !self.filter_of(&v).is_empty()
                {
                    self.filters.remove(&v);
                    return Effect::None;
                }
                if k.code == KeyCode::Esc
                    && self.bulk_mode
                    && self.screen() == &Screen::List(ViewKind::Compose)
                {
                    self.set_bulk_mode(false);
                    return Effect::None;
                }
                if let Some(e) = views::on_back(self) {
                    return e;
                }
                self.pop();
                return Effect::None;
            }
            _ => {}
        }
        if let Some(v) = self.current_view().cloned() {
            if let Some(next) = neighbour_view(&v, k.code) {
                self.goto(next);
                return Effect::None;
            }
            if k.code == KeyCode::Char('/') {
                self.mode = Mode::Filter(self.filter_of(&v).to_string());
                return Effect::None;
            }
            if self.move_selection(&v, k) {
                return Effect::None;
            }
        }
        if let Some(e) = views::on_key(self, k) {
            return e;
        }
        if self.current_view().is_none() && self.screen() != &Screen::Help {
            self.key_text(k);
        }
        Effect::None
    }

    /// Up/down/j/k/g/G/page keys on a list. Returns true if handled.
    fn move_selection(&mut self, v: &ViewKind, k: KeyEvent) -> bool {
        let rows = self.visible_rows(v);
        let cur = self.selection_in(v, &rows);
        let last = rows.len().saturating_sub(1);
        let next = match k.code {
            KeyCode::Up | KeyCode::Char('k') => cur.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => (cur + 1).min(last),
            KeyCode::Home | KeyCode::Char('g') => 0,
            KeyCode::End | KeyCode::Char('G') => last,
            KeyCode::PageUp => cur.saturating_sub(20),
            KeyCode::PageDown => (cur + 20).min(last),
            _ => return false,
        };
        self.set_selection(v, &rows, next);
        true
    }

    pub fn render(&mut self, f: &mut Frame) {
        let prompt = match &self.mode {
            Mode::Command(b) => Some((':', b.clone(), completions(b))),
            Mode::Filter(b) => Some(('/', b.clone(), vec![])),
            _ => None,
        };
        let a = chrome::areas(f.area(), prompt.is_some());
        if let Some((sigil, text, suggestions)) = &prompt {
            let shown: Vec<&str> = suggestions.iter().take(6).map(|s| s.as_ref()).collect();
            chrome::render_prompt(f, a.prompt, *sigil, text, &shown);
        }
        let screen = self.screen().clone();
        let mut hints = chrome::all_hints(&screen, self.bulk_mode);
        if crate::ui::bulk::cancellable(self) {
            for h in hints.iter_mut().filter(|h| h.0 == "ctrl+b") {
                h.1 = "cancel bulk";
            }
        }
        let info = self.header_info();
        if a.big {
            chrome::render_big_header(f, a.header, &info, &hints);
        } else {
            chrome::render_compact_header(f, a.header, &info);
        }
        let body = a.inner;
        match &screen {
            Screen::List(v) => {
                let mut spec = views::list_spec(self, v);
                spec.rows = filter_rows(spec.rows, self.filter_of(v));
                let bulk = (v == &ViewKind::Compose)
                    .then(|| crate::ui::bulk::title_line(self))
                    .flatten();
                chrome::render_frame(
                    f,
                    a.frame,
                    &v.title(),
                    Some(spec.rows.len()),
                    self.filter_of(v),
                    bulk,
                );
                let sel = self.selection_in(v, &spec.rows);
                self.set_selection(v, &spec.rows, sel);
                let offset = render_table(f, body, &spec, sel);
                let shown = body.height.saturating_sub(1) as usize; // minus the header row
                let end = (offset + shown).min(spec.rows.len());
                views::after_list_render(self, v, &spec.rows[offset.min(end)..end]);
            }
            Screen::Help => {
                chrome::render_frame(f, a.frame, "help", None, "", None);
                self.visible_running.clear();
                let under = self.nav.iter().rev().nth(1).cloned();
                let unavailable = match &self.compose {
                    ComposeAvail::Unavailable(e) => Some(e.as_str()),
                    _ => None,
                };
                help::render(f, body, under.as_ref(), unavailable, self.bulk_mode);
            }
            other => {
                chrome::render_frame(f, a.frame, &screen_title(other), None, "", None);
                self.visible_running.clear();
                views::render_screen(self, f, body, other)
            }
        }
        self.render_footer(f, a.footer, if a.big { &[] } else { &hints });
        if let Mode::Dialog(d) = &self.mode {
            d.render(f, f.area());
        }
    }

    fn header_info(&self) -> chrome::Info<'_> {
        let status = match &self.store.conn {
            ConnState::Connected => Span::styled("● connected", Style::new().green()),
            ConnState::Connecting => Span::styled("● connecting…", Style::new().yellow()),
            ConnState::Disconnected { .. } => {
                Span::styled("● disconnected — retrying", Style::new().red())
            }
        };
        chrome::Info {
            context: self.engine.context.as_deref().unwrap_or("-"),
            host: &self.engine.host,
            docker: self.engine.version.as_deref().unwrap_or(""),
            status,
        }
    }

    /// Breadcrumbs, then the status or (short terminals only) the key hints. Prompts open in
    /// their own box above the view.
    fn render_footer(&self, f: &mut Frame, area: Rect, hints: &[keys::Hint]) {
        let titles: Vec<String> = self.nav.iter().map(screen_title).collect();
        let mut spans = chrome::crumbs(&titles);
        match &self.status {
            Some(s) => spans.push(Span::styled(
                s.text.clone(),
                if s.error {
                    Style::new().red().bold()
                } else {
                    Style::new().green()
                },
            )),
            None => spans.extend(chrome::hint_spans(hints)),
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }
}

/// The view `←`/`→` lead to from `v`, in the order the views are listed, wrapping around.
fn neighbour_view(v: &ViewKind, key: KeyCode) -> Option<ViewKind> {
    let order = [
        ViewKind::Containers { project: None },
        ViewKind::Compose,
        ViewKind::Images,
        ViewKind::Volumes,
        ViewKind::Networks,
        ViewKind::Contexts,
    ];
    let i = match v {
        ViewKind::Containers { .. } => 0,
        other => order.iter().position(|o| o == other)?,
    };
    let n = order.len();
    let j = match key {
        KeyCode::Right => (i + 1) % n,
        KeyCode::Left => (i + n - 1) % n,
        _ => return None,
    };
    Some(order[j].clone())
}

fn screen_title(s: &Screen) -> String {
    match s {
        Screen::List(v) => v.title(),
        Screen::ContainerDetail { raw: false, .. } => "summary".into(),
        Screen::ContainerDetail { raw: true, .. } => "inspect".into(),
        Screen::Detail { .. } => "details".into(),
        Screen::Logs(_) => "logs".into(),
        Screen::Output(_) => "output".into(),
        Screen::Help => "help".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    pub fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }
    pub fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    fn app() -> App {
        App::new(&Config::default())
    }

    fn app_with_running_bulk(running: usize, queued: usize) -> App {
        use crate::ui::bulk::{Bulk, Item, ItemState, Verb, Work};
        let mut a = app();
        let item = |i: usize, state: ItemState| Item {
            name: format!("p{i}"),
            key: ProjectKey {
                endpoint: String::new(),
                name: format!("p{i}"),
            },
            work: Work::Api(crate::docker::actions::Action::ProjectRestart {
                name: format!("p{i}"),
                ids: vec![],
            }),
            state,
            output: Some(i),
        };
        a.bulk = Some(Bulk {
            verb: Verb::Down,
            endpoint: None,
            items: (0..running)
                .map(|i| item(i, ItemState::Running))
                .chain((running..running + queued).map(|i| item(i, ItemState::Queued)))
                .collect(),
            limit: running,
        });
        a
    }

    #[test]
    fn ctrl_c_asks_while_a_bulk_action_runs() {
        let mut a = app_with_running_bulk(40, 20);
        assert_eq!(a.handle_key(ctrl('c')), Effect::None);
        let Mode::Dialog(d) = &a.mode else {
            panic!("no question: {:?}", a.mode)
        };
        assert_eq!(d.title, "Quit");
        assert_eq!(
            d.body[0],
            "A bulk down is still running (40 running, 20 queued). Quit anyway?"
        );
        assert_eq!(
            a.handle_key(code(KeyCode::Enter)),
            Effect::None,
            "Cancel focused"
        );
        assert_eq!(a.mode, Mode::Normal);
        a.handle_key(ctrl('c'));
        a.handle_key(code(KeyCode::Right));
        assert_eq!(a.handle_key(code(KeyCode::Enter)), Effect::Quit, "OK quits");
        a.handle_key(ctrl('c'));
        assert_eq!(a.handle_key(ctrl('c')), Effect::Quit, "ctrl+c twice quits");
    }

    #[test]
    fn ctrl_c_quits_at_once_without_a_running_bulk() {
        assert_eq!(app().handle_key(ctrl('c')), Effect::Quit);
        let mut a = app_with_running_bulk(0, 0);
        assert_eq!(a.handle_key(ctrl('c')), Effect::Quit);
    }

    #[test]
    fn ctrl_b_toggles_bulk_mode_in_compose_view() {
        let mut a = app();
        a.goto(ViewKind::Compose);
        a.handle_key(ctrl('b'));
        assert!(a.bulk_mode);
        assert!(crate::ui::testing::render_to_string(&mut a, 120, 10).contains("BULK"));
        a.handle_key(ctrl('b'));
        assert!(!a.bulk_mode);
        assert!(!crate::ui::testing::render_to_string(&mut a, 120, 10).contains("BULK"));
    }

    #[test]
    fn ctrl_b_outside_compose_view_only_explains() {
        let mut a = app(); // containers view
        a.handle_key(ctrl('b'));
        assert!(!a.bulk_mode);
        assert_eq!(
            a.status.as_ref().unwrap().text,
            "bulk mode works in the compose view"
        );
    }

    #[test]
    fn bulk_mode_survives_pushed_screens_but_not_view_switches() {
        let mut a = app();
        a.goto(ViewKind::Compose);
        a.handle_key(ctrl('b'));
        a.push(Screen::Help);
        a.pop();
        assert!(a.bulk_mode, "push/pop keeps it");
        a.handle_key(code(KeyCode::Right));
        assert!(!a.bulk_mode, "another view turns it off");
    }

    #[test]
    fn bulk_mode_ends_on_context_switch() {
        let mut a = app();
        a.goto(ViewKind::Compose);
        a.handle_key(ctrl('b'));
        a.on_switched(Some("other".into()), "tcp://other:2375".into());
        assert!(!a.bulk_mode);
    }

    #[test]
    fn altgr_characters_still_type_into_the_filter() {
        // Windows reports AltGr+q (`@` on German layouts) as ctrl+alt+@
        let mut a = app();
        a.goto(ViewKind::Compose);
        a.handle_key(key('/'));
        a.handle_key(KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ));
        assert_eq!(a.filter_of(&ViewKind::Compose), "@");
    }

    #[test]
    fn ctrl_b_in_filter_prompt_is_ignored() {
        let mut a = app();
        a.goto(ViewKind::Compose);
        a.handle_key(key('/'));
        a.handle_key(ctrl('b'));
        assert_eq!(a.filter_of(&ViewKind::Compose), "");
        assert!(!a.bulk_mode);
    }

    #[test]
    fn arrows_cycle_through_the_views_and_wrap() {
        let mut a = app();
        let names = |a: &App| a.current_view().map(|v| v.title()).unwrap_or_default();
        let right = || code(KeyCode::Right);
        let mut seen = vec![names(&a)];
        for _ in 0..6 {
            a.handle_key(right());
            seen.push(names(&a));
        }
        assert_eq!(
            seen,
            [
                "containers",
                "compose",
                "images",
                "volumes",
                "networks",
                "contexts",
                "containers"
            ]
        );
        a.handle_key(code(KeyCode::Left));
        assert_eq!(names(&a), "contexts", "left wraps backwards");
        // from a project's containers, right goes on to compose
        a.goto(ViewKind::Containers {
            project: Some(crate::store::compose::ProjectKey {
                endpoint: String::new(),
                name: "shop".into(),
            }),
        });
        a.handle_key(right());
        assert_eq!(names(&a), "compose");
    }

    #[test]
    fn arrows_do_nothing_outside_lists() {
        let mut a = app();
        a.push(Screen::Help);
        a.handle_key(code(KeyCode::Right));
        assert_eq!(a.screen(), &Screen::Help);
    }

    #[test]
    fn command_prompt_opens_in_a_box_above_the_view() {
        let mut a = app();
        let t = crate::ui::testing::render_to_string(&mut a, 140, 30);
        let frame_row = |t: &str| t.lines().position(|l| l.contains("containers[")).unwrap();
        let closed = frame_row(&t);
        a.handle_key(key(':'));
        for c in "ima".chars() {
            a.handle_key(key(c));
        }
        let t = crate::ui::testing::render_to_string(&mut a, 140, 30);
        let lines: Vec<&str> = t.lines().collect();
        let prompt = lines.iter().position(|l| l.contains(":ima")).expect(&t);
        assert!(prompt < frame_row(&t), "prompt above the view:\n{t}");
        assert!(
            lines[prompt].starts_with('│') && lines[prompt - 1].starts_with('┌'),
            "boxed:\n{t}"
        );
        assert!(lines[prompt].contains("images"), "completion shown:\n{t}");
        assert!(
            !lines.last().unwrap().contains(":ima"),
            "not in the footer:\n{t}"
        );
        assert_eq!(frame_row(&t), closed + 3, "the view moves down by the box");
        a.handle_key(code(KeyCode::Esc));
        let t = crate::ui::testing::render_to_string(&mut a, 140, 30);
        assert_eq!(frame_row(&t), closed, "box closes again");
    }

    #[test]
    fn filter_prompt_opens_in_the_same_box() {
        let mut a = app();
        a.handle_key(key('/'));
        a.handle_key(key('w'));
        let t = crate::ui::testing::render_to_string(&mut a, 140, 12);
        let lines: Vec<&str> = t.lines().collect();
        let prompt = lines.iter().position(|l| l.contains("/w")).expect(&t);
        assert!(lines[prompt].starts_with('│'), "{t}");
        assert!(
            prompt
                < lines
                    .iter()
                    .position(|l| l.contains("containers["))
                    .unwrap(),
            "{t}"
        );
    }

    #[test]
    fn starts_on_default_view() {
        assert_eq!(
            app().nav,
            [Screen::List(ViewKind::Containers { project: None })]
        );
        let c = Config {
            default_view: "images".into(),
            ..Default::default()
        };
        assert_eq!(App::new(&c).nav, [Screen::List(ViewKind::Images)]);
    }

    #[test]
    fn esc_and_q_pop_but_not_past_root() {
        let mut a = app();
        a.push(Screen::ContainerDetail {
            id: "x".into(),
            raw: false,
        });
        assert!(matches!(a.handle_key(key('q')), Effect::None));
        assert_eq!(a.nav.len(), 1);
        a.push(Screen::ContainerDetail {
            id: "x".into(),
            raw: false,
        });
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.nav.len(), 1);
        assert!(matches!(a.handle_key(key('q')), Effect::None));
        assert!(matches!(a.handle_key(code(KeyCode::Esc)), Effect::None));
        assert_eq!(a.nav.len(), 1);
    }

    #[test]
    fn ctrl_c_quits_from_anywhere() {
        let mut a = app();
        assert!(matches!(a.handle_key(ctrl('c')), Effect::Quit));
        a.mode = Mode::Filter("x".into());
        assert!(matches!(a.handle_key(ctrl('c')), Effect::Quit));
        a.mode = Mode::Command("ima".into());
        assert!(matches!(a.handle_key(ctrl('c')), Effect::Quit));
        a.mode = Mode::Dialog(Dialog::confirm("Delete?", vec![], DialogAction::None));
        assert!(matches!(a.handle_key(ctrl('c')), Effect::Quit));
    }

    #[test]
    fn colon_enters_command_mode_and_enter_switches_view() {
        let mut a = app();
        a.handle_key(key(':'));
        assert!(matches!(a.mode, Mode::Command(_)));
        for c in "projects".chars() {
            a.handle_key(key(c));
        }
        a.handle_key(code(KeyCode::Enter));
        assert!(matches!(a.mode, Mode::Normal));
        assert_eq!(a.nav, [Screen::List(ViewKind::Compose)]);
    }

    #[test]
    fn unknown_command_sets_error_status() {
        let mut a = app();
        a.handle_key(key(':'));
        a.handle_key(key('x'));
        a.handle_key(code(KeyCode::Enter));
        assert!(a.status.as_ref().unwrap().text.contains("unknown command"));
        assert_eq!(
            a.nav,
            [Screen::List(ViewKind::Containers { project: None })]
        );
    }

    #[test]
    fn colon_q_does_not_quit() {
        let mut a = app();
        a.handle_key(key(':'));
        a.handle_key(key('q'));
        assert!(matches!(a.handle_key(code(KeyCode::Enter)), Effect::None));
    }

    #[test]
    fn slash_filters_current_view_and_esc_clears() {
        let mut a = app();
        let v = ViewKind::Containers { project: None };
        a.handle_key(key('/'));
        a.handle_key(key('w'));
        a.handle_key(key('e'));
        assert_eq!(a.filter_of(&v), "we");
        a.handle_key(code(KeyCode::Enter));
        assert!(matches!(a.mode, Mode::Normal));
        assert_eq!(a.filter_of(&v), "we");
        // esc in normal mode with an active filter clears it before navigating back
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.filter_of(&v), "");
        a.handle_key(key('/'));
        a.handle_key(key('z'));
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.filter_of(&v), "");
        assert!(matches!(a.mode, Mode::Normal));
    }

    #[test]
    fn question_mark_opens_help() {
        let mut a = app();
        a.handle_key(key('?'));
        assert_eq!(a.nav.last(), Some(&Screen::Help));
        a.handle_key(key('q'));
        assert_eq!(a.nav.len(), 1);
    }

    #[test]
    fn renders_header_with_context() {
        let mut a = app();
        a.engine = EngineInfo {
            context: Some("colima".into()),
            host: "unix:///c.sock".into(),
            version: Some("28.1".into()),
            ..Default::default()
        };
        let text = crate::ui::testing::render_to_string(&mut a, 100, 10);
        assert!(
            text.contains("colima") && text.contains("unix:///c.sock"),
            "{text}"
        );
    }

    fn cdetail(id: &str) -> Screen {
        Screen::ContainerDetail {
            id: id.into(),
            raw: false,
        }
    }

    fn cev(time: i64, action: &str) -> crate::ui::views::events::ContainerEvent {
        crate::ui::views::events::ContainerEvent {
            time,
            action: action.into(),
            exit_code: None,
            signal: None,
            image: None,
            old_name: None,
        }
    }

    fn start_events(r: &[Request]) -> Vec<(u64, String)> {
        r.iter()
            .filter_map(|r| match r {
                Request::StartEvents { generation, id } => Some((*generation, id.clone())),
                _ => None,
            })
            .collect()
    }

    fn lines_of(a: &App) -> Vec<String> {
        crate::ui::views::text_lines(a, a.screen())
            .unwrap()
            .iter()
            .map(|l| l.to_string())
            .collect()
    }

    fn loaded(a: &mut App, id: &str) {
        let mut summary = crate::ui::views::container_detail::Summary::default();
        summary.section("General", vec![("name".into(), "web".into())]);
        a.on_msg(AppMsg::Detail(
            DetailKey::Container(id.into()),
            DetailResult::Loaded {
                summary,
                raw: "{}".into(),
            },
        ));
    }

    #[test]
    fn opening_container_detail_starts_events() {
        let mut a = app();
        a.push(cdetail("c1"));
        assert_eq!(start_events(&a.take_requests()), [(1, "c1".to_string())]);
        assert_eq!(a.events.as_ref().unwrap().id, "c1");
    }

    #[test]
    fn raw_toggle_keeps_stream() {
        let mut a = app();
        a.push(cdetail("c1"));
        a.take_requests();
        a.handle_key(key('y'));
        let r = a.take_requests();
        assert!(start_events(&r).is_empty(), "{r:?}");
        assert!(!r.contains(&Request::StopEvents), "{r:?}");
        assert!(a.events.is_some());
    }

    #[test]
    fn pop_stops_events() {
        let mut a = app();
        a.push(cdetail("c1"));
        a.take_requests();
        a.pop();
        assert!(a.events.is_none());
        assert!(a.take_requests().contains(&Request::StopEvents));
    }

    #[test]
    fn goto_stops_events() {
        let mut a = app();
        a.push(cdetail("c1"));
        a.take_requests();
        a.goto(ViewKind::Images);
        assert!(a.events.is_none());
        assert!(a.take_requests().contains(&Request::StopEvents));
    }

    #[test]
    fn stale_generation_ignored() {
        let mut a = app();
        a.push(cdetail("c1"));
        a.push(cdetail("c2"));
        let r = a.take_requests();
        assert_eq!(
            start_events(&r),
            [(1, "c1".to_string()), (2, "c2".to_string())]
        );
        assert!(r.contains(&Request::StopEvents));
        a.on_msg(AppMsg::ContainerEvent(1, Ok(cev(1, "start"))));
        assert!(a.events.as_ref().unwrap().log.events().is_empty());
        a.on_msg(AppMsg::ContainerEvent(2, Ok(cev(1, "start"))));
        assert_eq!(a.events.as_ref().unwrap().log.events().len(), 1);
    }

    #[test]
    fn pop_back_to_other_container_restarts_its_events() {
        let mut a = app();
        a.push(cdetail("c1"));
        a.push(cdetail("c2"));
        a.take_requests();
        a.pop();
        assert_eq!(start_events(&a.take_requests()), [(3, "c1".to_string())]);
        assert_eq!(a.events.as_ref().unwrap().id, "c1");
    }

    #[test]
    fn destroy_keeps_events() {
        let mut a = app();
        a.push(cdetail("c1"));
        a.on_msg(AppMsg::ContainerEvent(1, Ok(cev(1, "die"))));
        a.on_msg(AppMsg::ContainerEvent(1, Ok(cev(2, "destroy"))));
        a.on_msg(AppMsg::Detail(
            DetailKey::Container("c1".into()),
            DetailResult::Gone,
        ));
        let t = lines_of(&a);
        assert!(t.iter().any(|l| l.contains("no longer exists")), "{t:?}");
        assert!(t.iter().any(|l| l.contains("destroy")), "{t:?}");
    }

    #[test]
    fn stream_error_shown() {
        let mut a = app();
        a.push(cdetail("c1"));
        loaded(&mut a, "c1");
        a.on_msg(AppMsg::ContainerEvent(1, Err("boom".into())));
        let t = lines_of(&a);
        assert!(
            t.iter().any(|l| l.contains("event stream stopped: boom")),
            "{t:?}"
        );
    }

    #[test]
    fn summary_ends_with_events_none() {
        let mut a = app();
        a.push(cdetail("c1"));
        loaded(&mut a, "c1");
        let t = lines_of(&a);
        assert_eq!(
            t.iter().rev().find(|l| !l.is_empty()).map(String::as_str),
            Some("Events: <none>"),
            "{t:?}"
        );
        a.handle_key(key('y'));
        assert!(!lines_of(&a).iter().any(|l| l.contains("Events:")));
    }
}
