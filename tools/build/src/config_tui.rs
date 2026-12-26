//! Terminal editor for native configuration.
mod browse;
mod catalog;
mod mouse;
mod presentation;
mod profiles;
mod syntax;
mod table;

use catalog::{Index, Link, Row};
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use nxrs_build::{
    config_edit::{problem, Draft, FieldKey, Preview, Session},
    Result,
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Cell, Paragraph, Table, Wrap},
    Frame, Terminal,
};
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    collections::BTreeSet,
    io::{self, IsTerminal},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

struct Restore;
impl Restore {
    fn terminal() {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        let _ = terminal::disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        Self::terminal();
    }
}

#[derive(Clone, Copy)]
enum Pane {
    List,
    Detail,
    Review,
}

enum Editor {
    Search,
    Picker(Picker),
    FindProfiles(u64),
    ConfirmSwitch(String),
    Switching(String),
    ProfileError(String),
    Quit,
    Value {
        name: String,
        pin: bool,
    },
    ProfileValue {
        field: FieldKey,
        cursor: usize,
    },
    ProfileQuery(profiles::PreviousQuery),
    Choose {
        options: Vec<String>,
        selected: usize,
    },
    Related {
        links: Vec<Link>,
        selected: usize,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerKind {
    Groups,
    Profiles,
}

struct Picker {
    kind: PickerKind,
    options: Vec<Vec<String>>,
    terms: Vec<String>,
    matches: Vec<usize>,
    selected: usize,
}

impl Picker {
    fn new(kind: PickerKind, options: Vec<Vec<String>>, current: &[String]) -> Self {
        let selected = options.iter().position(|path| path == current).unwrap_or(0);
        let terms = options
            .iter()
            .map(|path| {
                if path.is_empty() {
                    "all groups".into()
                } else {
                    path.join(" › ").to_lowercase()
                }
            })
            .collect();
        let matches = (0..options.len()).collect();
        Self {
            kind,
            options,
            terms,
            matches,
            selected,
        }
    }

    fn filter(&mut self, query: &str) {
        let query = query.to_lowercase();
        self.matches.clear();
        self.matches.extend(
            self.terms
                .iter()
                .enumerate()
                .filter_map(|(index, term)| term.contains(&query).then_some(index)),
        );
        self.selected = 0;
    }
}

struct Navigation {
    filter: String,
    group: Vec<String>,
    changed_only: bool,
    selected: String,
}

enum Work {
    Preview(u64, Draft, bool),
    Save(u64, Preview, bool),
    Compare(u64, FieldKey, Draft),
    FindProfiles(u64),
    SwitchProfile(u64, String),
}

enum Resolved {
    Menu(Value),
    Preview(u64, Preview),
    Compared(u64, FieldKey, String),
    Profiles(u64, Result<Vec<(String, String)>>),
    Switched(u64, Result<(Arc<Session>, Preview)>),
    Save {
        revision: u64,
        preview: Preview,
        result: Result<Arc<Session>>,
        published: bool,
    },
}

#[derive(Default)]
struct ResolvedView {
    index: Option<Index>,
    baseline: Option<Arc<Value>>,
    impact: Option<presentation::Impact>,
}

impl Resolved {
    fn view(&self, baseline: &mut Option<Arc<Value>>) -> ResolvedView {
        let report = match self {
            Self::Menu(symbols) => {
                return ResolvedView {
                    index: Some(Index::new(symbols)),
                    ..ResolvedView::default()
                };
            }
            Self::Compared(..) | Self::Profiles(..) | Self::Switched(_, Err(_)) => {
                return ResolvedView::default();
            }
            Self::Switched(_, Ok((_, preview))) => {
                *baseline = None;
                &preview.report
            }
            Self::Preview(_, preview) | Self::Save { preview, .. } => &preview.report,
        };
        let index = report["symbols"]
            .is_object()
            .then(|| Index::new(&report["symbols"]));
        if index.is_some()
            && (baseline.is_none() || matches!(self, Self::Save { result: Ok(_), .. }))
        {
            *baseline = Some(Arc::new(effective_values(report)));
            return ResolvedView {
                index,
                baseline: baseline.clone(),
                impact: Some(presentation::Impact::default()),
            };
        }
        ResolvedView {
            index,
            baseline: baseline.clone(),
            impact: presentation::Impact::between(baseline.as_deref(), report),
        }
    }
}

struct Screen {
    session: Arc<Session>,
    sender: mpsc::Sender<Work>,
    draft: Draft,
    revision: u64,
    profile_query: u64,
    pending: bool,
    saving: bool,
    retry: bool,
    preview: Option<Preview>,
    baseline: Option<Arc<Value>>,
    last_resolved: Option<Value>,
    index: Index,
    impact: Option<presentation::Impact>,
    profiles: Option<profiles::Browser>,
    profile_mode: bool,
    resolved_mode: bool,
    show_hidden: bool,
    filter: String,
    group: Vec<String>,
    changed_only: bool,
    technical: bool,
    selected: usize,
    pane: Pane,
    editor: Option<Editor>,
    input: String,
    message: String,
    save_error: Option<String>,
    scroll: u16,
    history: Vec<Navigation>,
    mouse_areas: mouse::Areas,
}

pub fn select(kind: &str, flag: &str, choices: &[String], interactive: bool) -> Result<String> {
    if let [choice] = choices {
        return Ok(choice.clone());
    }
    if !interactive || !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(format!("select {flag} ({})", choices.join(", ")));
    }
    use std::io::Write;
    eprintln!("Choose {kind}");
    for (index, choice) in choices.iter().enumerate() {
        eprintln!("  {}. {choice}", index + 1);
    }
    eprint!("Number or Enter to cancel: ");
    io::stderr().flush().map_err(|e| e.to_string())?;
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .map_err(|e| e.to_string())?;
    let selection = input
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| choices.get(index));
    selection
        .cloned()
        .ok_or_else(|| format!("no {kind} selected"))
}

pub fn run(session: Session, sync_editor: impl Fn(&Session) -> Result<()> + Send) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(
            "cargo nxrs config needs a terminal; use config check, show, or explain for scripts"
                .into(),
        );
    }
    let session = Arc::new(session);
    let (sender, work) = mpsc::channel();
    let (results, receiver) = mpsc::channel();
    let mut worker_session = Arc::clone(&session);
    thread::scope(|scope| {
        scope.spawn(move || {
            let mut inspection = nxrs_build::nuttx::Inspection::editor();
            let mut menu = browse::Cache::for_session(&worker_session);
            let mut baseline = None;
            let mut latest_native = None;
            if menu
                .as_ref()
                .and_then(browse::Cache::load)
                .is_some_and(|symbols| {
                    let done = Resolved::Menu(symbols);
                    let view = done.view(&mut baseline);
                    results.send((done, view)).is_err()
                })
            {
                return;
            }
            let mut queued = None;
            while let Some(mut request) = queued.take().or_else(|| work.recv().ok()) {
                if matches!(request, Work::Compare(..)) {
                    queued = work.try_recv().ok();
                    if matches!(queued, Some(Work::Preview(..) | Work::Compare(..))) {
                        continue;
                    }
                }
                // Keep the newest queued revision when resolution or input bursts overlap.
                if matches!(request, Work::Preview(..)) {
                    while let Ok(next) = work.try_recv() {
                        if !matches!(next, Work::Preview(..)) {
                            queued = Some(next);
                            break;
                        }
                        request = next;
                    }
                }
                let done = match request {
                    Work::Preview(revision, draft, full) => {
                        let cargo_edit = draft.profile.keys().any(|key| {
                            key.path.first().is_some_and(|name| name == "cargo")
                        });
                        inspection.include_components(full || cargo_edit);
                        let preview = worker_session
                            .preview(&draft, &mut inspection)
                            .unwrap_or_else(problem);
                        latest_native = Some((
                            revision,
                            presentation::NativeValues::from_report(&preview.report),
                        ));
                        Resolved::Preview(revision, preview)
                    }
                    Work::Compare(revision, field, mut draft) => {
                        inspection.include_components(false);
                        let text = if let Some((_, current)) =
                            latest_native.as_ref().filter(|(id, _)| *id == revision)
                        {
                            draft.profile.remove(&field);
                            let without = worker_session
                                .preview(&draft, &mut inspection)
                                .unwrap_or_else(problem);
                            current.compare(&without)
                        } else {
                            "The current draft has not resolved yet.".into()
                        };
                        Resolved::Compared(revision, field, text)
                    }
                    Work::FindProfiles(query) => Resolved::Profiles(
                        query,
                        nxrs_build::profile::nuttx_product_profiles(&worker_session.root),
                    ),
                    Work::SwitchProfile(revision, name) => {
                        inspection.include_components(false);
                        let result = worker_session
                            .switch_profile(&name, &mut inspection)
                            .map(|(session, preview)| (Arc::new(session), preview));
                        if let Ok((session, _)) = &result {
                            worker_session = Arc::clone(session);
                            latest_native = None;
                        }
                        Resolved::Switched(revision, result)
                    }
                    Work::Save(revision, preview, retry) => {
                        let mut verification = nxrs_build::nuttx::Inspection::new();
                        let (result, published) = match if retry {
                            Ok(true)
                        } else {
                            worker_session
                                .verify(&preview, &mut verification)
                                .and_then(|_| worker_session.publish(&preview))
                        } {
                            Ok(true) => {
                                let result = worker_session
                                    .sync(&preview, &mut verification)
                                    .and_then(|_| sync_editor(&worker_session))
                                    .and_then(|_| worker_session.refresh(&preview))
                                    .map(Arc::new);
                                if let Ok(session) = &result {
                                    worker_session = Arc::clone(session);
                                }
                                (result, true)
                            }
                            Ok(false) => (Ok(Arc::clone(&worker_session)), false),
                            Err(error) => (Err(error), false),
                        };
                        Resolved::Save {
                            revision,
                            preview,
                            result,
                            published,
                        }
                    }
                };
                if matches!(&done, Resolved::Preview(..)) {
                    if queued.is_none() {
                        queued = work.try_recv().ok();
                    }
                    if matches!(queued, Some(Work::Preview(..))) {
                        continue;
                    }
                }
                let snapshot = match &done {
                    Resolved::Preview(_, preview) => menu.take().map(|cache| (cache, preview)),
                    Resolved::Save {
                        preview,
                        result: Ok(session),
                        published: true,
                        ..
                    } => browse::Cache::for_session(session).map(|cache| (cache, preview)),
                    Resolved::Switched(_, Ok((session, preview))) => {
                        browse::Cache::for_session(session).map(|cache| (cache, preview))
                    }
                    _ => None,
                }
                .and_then(|(cache, preview)| {
                    browse::snapshot(&preview.report["symbols"]).map(|symbols| (cache, symbols))
                });
                let view = done.view(&mut baseline);
                let delivered = results.send((done, view)).is_ok();
                if let Some((cache, symbols)) = snapshot {
                    cache.store(&worker_session.root, symbols);
                }
                if !delivered {
                    break;
                }
            }
        });
        let mut screen = Screen {
            session,
            sender,
            draft: Draft::default(),
            revision: 0,
            profile_query: 0,
            pending: false,
            saving: false,
            retry: false,
            preview: None,
            baseline: None,
            last_resolved: None,
            index: Index::default(),
            impact: None,
            profiles: None,
            profile_mode: false,
            resolved_mode: false,
            show_hidden: false,
            filter: String::new(),
            group: Vec::new(),
            changed_only: false,
            technical: false,
            selected: 0,
            pane: Pane::List,
            editor: None,
            input: String::new(),
            message: String::new(),
            save_error: None,
            scroll: 0,
            history: Vec::new(),
            mouse_areas: mouse::Areas::default(),
        };
        screen.resolve()?;
        terminal::enable_raw_mode().map_err(|e| e.to_string())?;
        let restore = Restore;
        let previous_hook = Arc::new(std::panic::take_hook());
        let restore_hook = Arc::clone(&previous_hook);
        std::panic::set_hook(Box::new(move |info| {
            Restore::terminal();
            restore_hook(info);
        }));
        let result = (|| {
            execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)
                .map_err(|e| e.to_string())?;
            let mut terminal =
                Terminal::new(CrosstermBackend::new(io::stdout())).map_err(|e| e.to_string())?;
            let mut redraw = true;
            let mut last_draw = Instant::now();
            loop {
                let mut clear = false;
                while let Ok((done, view)) = receiver.try_recv() {
                    clear |= matches!(done, Resolved::Save { .. } | Resolved::Switched(..))
                        || screen.baseline.is_none();
                    screen.accept_view(done, view);
                    redraw = true;
                }
                if clear {
                    // Initial preparation and save can print native tool output.
                    terminal.clear().map_err(|e| e.to_string())?;
                }
                let busy = screen.activity().is_some();
                if redraw || (busy && last_draw.elapsed() >= Duration::from_millis(120)) {
                    terminal
                        .draw(|frame| screen.render(frame))
                        .map_err(|e| e.to_string())?;
                    redraw = false;
                    last_draw = Instant::now();
                }
                // Idle input blocks. While a native result is due, use a
                // bounded wait so it can be shown without a keystroke.
                if !busy || event::poll(Duration::from_millis(30)).map_err(|e| e.to_string())?
                {
                    match event::read().map_err(|e| e.to_string())? {
                        Event::Key(key) if key.kind != KeyEventKind::Release => {
                            if screen.key(key)? {
                                return Ok(());
                            }
                            redraw = true;
                        }
                        Event::Mouse(event) => redraw = screen.mouse(event)?,
                        Event::Resize(..) => redraw = true,
                        _ => {}
                    }
                }
            }
        })();
        drop(restore);
        std::panic::set_hook(Box::new(move |info| previous_hook(info)));
        // Drop the input sender before the scoped worker joins.
        drop(screen);
        result
    })
}

impl Screen {
    fn resolve(&mut self) -> Result<()> {
        self.revision += 1;
        self.pending = true;
        self.message.clear();
        self.save_error = None;
        if let Some(profiles) = &mut self.profiles {
            profiles.effect = None;
            profiles.show_effect = false;
            profiles.refresh_query(&self.draft);
        }
        self.sender
            .send(Work::Preview(self.revision, self.draft.clone(), self.resolved_mode))
            .map_err(|e| e.to_string())
    }

    #[cfg(test)]
    fn accept(&mut self, done: Resolved) {
        let view = done.view(&mut self.baseline.clone());
        self.accept_view(done, view);
    }

    fn accept_view(&mut self, done: Resolved, view: ResolvedView) {
        match done {
            Resolved::Compared(revision, field, text) if revision == self.revision => {
                if let Some(browser) = &mut self.profiles {
                    if let Some((pending_field, result)) = &mut browser.effect {
                        if field == *pending_field {
                            *result = Some(text);
                        }
                    }
                }
            }
            Resolved::Menu(symbols) => {
                self.last_resolved = Some(symbols);
                self.index = view.index.unwrap_or_default();
            }
            Resolved::Profiles(query, result)
                if matches!(self.editor, Some(Editor::FindProfiles(id)) if id == query) =>
            {
                let board = value_string(&self.session.profile.data["board"]).to_owned();
                let active = self.session.profile.name().to_owned();
                self.editor = Some(match result {
                    Ok(mut profiles) => {
                        match profiles.binary_search_by(|(name, _)| name.cmp(&active)) {
                            Ok(index) => profiles[index].1 = board.clone(),
                            Err(index) => profiles.insert(index, (active.clone(), board.clone())),
                        }
                        let paths = profiles
                            .into_iter()
                            .map(|(name, board)| vec![board, name])
                            .collect();
                        Editor::Picker(Picker::new(PickerKind::Profiles, paths, &[board, active]))
                    }
                    Err(error) => Editor::ProfileError(error),
                });
            }
            Resolved::Switched(revision, result) if revision == self.revision => {
                match result {
                    Ok((session, preview)) => {
                        self.revision += 1;
                        self.session = session;
                        self.editor = None;
                        self.draft = Draft::default();
                        self.profiles = None;
                        self.resolved_mode = false;
                        self.show_hidden = false;
                        self.filter.clear();
                        self.group.clear();
                        self.changed_only = false;
                        self.technical = false;
                        self.pane = Pane::List;
                        self.scroll = 0;
                        self.selected = 0;
                        self.history.clear();
                        self.save_error = None;
                        self.replace_preview(preview, view);
                        self.message = format!("Opened {}", self.session.profile.name());
                        if self.profile_mode {
                            self.load_profiles();
                        }
                    }
                    Err(error) => self.editor = Some(Editor::ProfileError(error)),
                }
            }
            Resolved::Preview(revision, preview) if revision == self.revision => {
                let selected = self.selected_row();
                self.pending = false;
                self.message.clear();
                if self.baseline.is_none() {
                    self.last_resolved = None;
                }
                self.replace_preview(preview, view);
                self.restore_visible_group();
                if matches!(&self.editor, Some(Editor::Picker(picker)) if picker.kind == PickerKind::Groups) {
                    let groups = self.groups();
                    if matches!(&self.editor, Some(Editor::Picker(picker)) if picker.options != groups)
                    {
                        self.editor = None;
                    }
                }
                self.preserve_selection(selected.as_ref());
                if !self.has_catalog() && !self.problems().is_empty() {
                    if !matches!(&self.editor,
                        Some(Editor::FindProfiles(_) | Editor::ConfirmSwitch(_) | Editor::Switching(_))
                        | Some(Editor::Picker(Picker { kind: PickerKind::Profiles, .. })))
                    {
                        self.editor = None;
                    }
                    self.pane = Pane::Detail;
                }
            }
            Resolved::Save {
                revision,
                mut preview,
                result,
                published,
            } if revision == self.revision => {
                let selected = self.selected_row();
                self.saving = false;
                match result {
                    Ok(session) => {
                        self.session = session;
                        self.profiles = None;
                        if self.profile_mode {
                            self.load_profiles();
                        }
                        self.retry = false;
                        self.save_error = None;
                        self.draft = Draft::default();
                        // A saved request is no longer in Changed. Return to
                        // browsing instead of treating its removal as hidden.
                        self.changed_only = false;
                        self.history.clear();
                        preview.edits.clear();
                        preview.authored.clear();
                        self.message = if published {
                            "Synced. Continue editing with Tab or Escape."
                        } else {
                            "No source changes."
                        }
                        .into();
                    }
                    Err(error) if published => {
                        self.retry = true;
                        self.save_error = Some(error);
                        self.message =
                            "Saved; sync failed. Review the error, then press S to retry.".into();
                    }
                    Err(error) => {
                        self.save_error = Some(error);
                        self.message = "Save failed. Review the error below.".into();
                    }
                }
                self.replace_preview(preview, view);
                if let Some(row) = selected {
                    if let Some(index) = self.rows().iter().position(|candidate| *candidate == row)
                    {
                        self.selected = index;
                    } else if let Some(name) = row
                        .setting()
                        .filter(|name| self.catalog().get(*name).is_some())
                    {
                        // Changed includes unavailable settings. Preserve their
                        // identity after saving even though the filter is cleared.
                        let pane = self.pane;
                        self.focus_symbol(name);
                        self.pane = pane;
                    } else {
                        self.selected = 0;
                    }
                } else {
                    self.selected = 0;
                }
            }
            _ => {}
        }
    }

    fn replace_preview(&mut self, preview: Preview, view: ResolvedView) {
        self.baseline = view.baseline;
        self.impact = view.impact;
        if preview.report["symbols"].is_object() {
            self.last_resolved = None;
        } else if let Some(previous) = self.preview.as_mut() {
            if previous.report["symbols"].is_object() {
                self.last_resolved = Some(previous.report["symbols"].take());
            }
        }
        self.preview = Some(preview);
        if self.resolved_mode {
            self.profiles = None;
            self.load_profiles();
        }
        if let Some(index) = view.index {
            self.index = index;
        } else if !self.has_catalog() {
            self.index = Index::default();
        }
    }

    fn has_catalog(&self) -> bool {
        self.catalog().is_object()
    }

    fn catalog(&self) -> &Value {
        self.preview
            .as_ref()
            .filter(|p| p.report["symbols"].is_object())
            .map(|p| &p.report["symbols"])
            .or(self.last_resolved.as_ref())
            .unwrap_or(&Value::Null)
    }

    fn problems(&self) -> &[Value] {
        self.preview
            .as_ref()
            .and_then(|preview| preview.report["problems"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn stale_catalog(&self) -> bool {
        self.has_catalog()
            && !self.saving
            && (self.pending
                || self
                    .preview
                    .as_ref()
                    .is_none_or(|preview| !preview.report["symbols"].is_object()))
    }

    fn selected_name(&self) -> Option<String> {
        self.rows()
            .get(self.selected)
            .and_then(Row::setting)
            .map(str::to_owned)
    }

    fn selected_row(&self) -> Option<Row> {
        self.rows().get(self.selected).cloned()
    }

    fn requested(&self, name: &str) -> bool {
        self.draft.symbols.contains_key(name) || self.draft.pins.contains_key(name)
    }

    fn has_unsaved_edits(&self) -> bool {
        if self.retry {
            // Source publication succeeded; exiting cannot discard it.
            return false;
        }
        self.preview.as_ref().is_some_and(|p| !p.edits.is_empty())
            || ((self.pending
                || self
                    .preview
                    .as_ref()
                    .is_none_or(|p| !p.report["symbols"].is_object()))
                && !self.draft.is_empty())
    }

    fn remember(&mut self, name: String) {
        self.history.push(Navigation {
            filter: self.filter.clone(),
            group: self.group.clone(),
            changed_only: self.changed_only,
            selected: name,
        });
    }

    fn focus_symbol(&mut self, name: &str) {
        self.filter = format!("CONFIG_{name}");
        self.group.clear();
        self.changed_only = false;
        self.selected = 0;
        self.pane = Pane::Detail;
        self.scroll = 0;
    }

    fn groups(&self) -> Vec<Vec<String>> {
        self.index.groups(self.show_hidden)
    }

    fn restore_visible_group(&mut self) {
        while !self.group.is_empty() && !self.index.has_group(&self.group, self.show_hidden) {
            self.group.pop();
        }
    }

    fn setting_position(&self, name: &str) -> Option<usize> {
        self.rows()
            .iter()
            .position(|row| row.setting() == Some(name))
    }

    fn preserve_selection(&mut self, selected: Option<&Row>) {
        let rows = self.rows();
        if let Some(index) = rows
            .iter()
            .position(|candidate| Some(candidate) == selected)
        {
            self.selected = index;
        } else if let Some(name) = selected
            .and_then(Row::setting)
            .filter(|name| self.catalog().get(*name).is_some())
        {
            // An edited prerequisite can hide the current row. Keep its detail
            // visible so the next key cannot silently operate on another setting.
            self.remember(name.to_owned());
            let pane = self.pane;
            self.focus_symbol(name);
            if matches!(pane, Pane::Review) {
                self.pane = Pane::Review;
            }
            self.message = "This setting is now unavailable; its details remain available.".into();
        } else {
            self.selected = self.selected.min(rows.len().saturating_sub(1));
        }
    }

    fn rows(&self) -> Arc<[Row]> {
        if self.changed_only {
            self.draft
                .symbols
                .keys()
                .chain(self.draft.pins.keys())
                .filter(|name| self.index.contains(name))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|name| Row::Setting(name.clone()))
                .collect()
        } else if self.filter.is_empty() {
            self.index.group(&self.group, self.show_hidden)
        } else {
            self.index.search(&self.filter)
        }
    }

    #[cfg(test)]
    fn names(&self) -> Vec<String> {
        self.rows()
            .iter()
            .filter_map(Row::setting)
            .map(str::to_owned)
            .collect()
    }

    fn enter_group(&mut self, group: Vec<String>) {
        self.group = group;
        self.filter.clear();
        self.changed_only = false;
        self.history.clear();
        self.selected = 0;
        self.scroll = 0;
        self.pane = Pane::List;
        self.message.clear();
    }

    fn save(&mut self) -> Result<()> {
        self.scroll = 0;
        if !matches!(self.pane, Pane::Review) {
            self.pane = Pane::Review;
            self.message = "Review the edits, then press S to save and sync.".into();
            return Ok(());
        }
        if self.pending || self.saving {
            return Ok(());
        }
        let Some(preview) = self.preview.take() else {
            return Ok(());
        };
        if let Err(error) = nxrs_build::nuttx_config::check_report(&preview.report) {
            self.message = error
                .lines()
                .next()
                .unwrap_or("Resolve the draft before saving.")
                .into();
            self.preview = Some(preview);
            return Ok(());
        }
        self.saving = true;
        self.sender
            .send(Work::Save(self.revision, preview, self.retry))
            .map_err(|e| e.to_string())
    }

    fn desired_choice(&self, name: &str) -> Option<&str> {
        let choice = &self.catalog()[name]["choice"];
        choice["alternatives"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|name| self.draft.symbols.get(*name).and_then(Option::as_deref) == Some("y"))
            .or_else(|| {
                choice["selected"].as_str().filter(|selected| {
                    !self.pending || !matches!(self.draft.symbols.get(*selected), Some(None))
                })
            })
    }

    fn edit(&mut self, name: String, pin: bool) -> Result<()> {
        if self.baseline.is_none() {
            self.message = "Wait for NuttX to load the current settings.".into();
            return Ok(());
        }
        if self.saving || self.retry {
            return Ok(());
        }
        let symbol = &self.catalog()[&name];
        let available = catalog::visible_at(symbol, self.menu_context());
        if !available && self.menu_context().is_some() {
            self.message = "This prompt is unavailable in the current menu.".into();
            return Ok(());
        }
        let requested = self.draft.symbols.get(&name).and_then(Option::as_deref);
        if pin {
            self.input = self
                .draft
                .pins
                .get(&name)
                .copied()
                .map(|value| value.to_string())
                .unwrap_or_else(|| value_string(&symbol["effective"]).to_owned());
            self.editor = Some(Editor::Value { name, pin: true });
        } else if symbol.get("ownership").is_some() || !available {
            self.message = "Read Owned by or Requires in the detail pane.".into();
        } else if let Some(alternatives) = symbol["choice"]["alternatives"].as_array() {
            let options = alternatives
                .iter()
                .filter_map(Value::as_str)
                .filter(|key| {
                    self.catalog()[*key]["visibility"] != "n"
                        && self.catalog()[*key].get("ownership").is_none()
                })
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let selected = options
                .iter()
                .position(|key| self.desired_choice(&name) == Some(key.as_str()))
                .unwrap_or(0);
            self.editor = Some(Editor::Choose { options, selected });
        } else if let Some(values) = symbol["assignable"]
            .as_array()
            .filter(|values| !values.is_empty())
        {
            if self.pending && matches!(self.draft.symbols.get(&name), Some(None)) {
                self.message = "Wait for the inherited value before toggling this setting.".into();
                return Ok(());
            }
            let current = requested.unwrap_or_else(|| value_string(&symbol["effective"]));
            if values.len() < 2 {
                self.message =
                    "Only one value is assignable. Review Enabled by and Requires.".into();
                return Ok(());
            }
            let next = values
                .iter()
                .position(|value| value.as_str() == Some(current))
                .map_or(0, |index| (index + 1) % values.len());
            self.draft
                .symbols
                .insert(name, Some(value_string(&values[next]).to_owned()));
            self.resolve()?;
        } else {
            self.input = match requested {
                Some(value) if symbol["type"] == "string" => unquote_request(value),
                Some(value) => value.to_owned(),
                None => value_string(&symbol["effective"]).into(),
            };
            self.editor = Some(Editor::Value { name, pin: false });
        }
        Ok(())
    }

    fn edited_input(&mut self, editor: Editor, key: KeyEvent) -> Result<()> {
        match editor {
            Editor::FindProfiles(_) | Editor::ProfileError(_) => {
                if !matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                    self.editor = Some(editor);
                }
            }
            Editor::Switching(_) => self.editor = Some(editor),
            Editor::ConfirmSwitch(name) => match key.code {
                KeyCode::Char('y' | 'Y') => self.switch_profile(name)?,
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('n' | 'N') => {}
                _ => self.editor = Some(Editor::ConfirmSwitch(name)),
            },
            Editor::ProfileQuery(previous) => {
                let Some(browser) = &mut self.profiles else {
                    return Ok(());
                };
                match key.code {
                    KeyCode::Esc => {
                        browser.cancel_query(previous);
                        return Ok(());
                    }
                    KeyCode::Enter => return Ok(()),
                    _ => {}
                }
                let Some(text) = browser.query_text() else {
                    return Ok(());
                };
                let changed = match key.code {
                    KeyCode::Backspace => text.pop().is_some(),
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        text.clear();
                        true
                    }
                    KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        text.push(ch);
                        true
                    }
                    _ => false,
                };
                if changed {
                    browser.selected = 0;
                    browser.refresh_query(&self.draft);
                } else {
                    browser.selected = move_index(browser.selected, browser.length(), key.code);
                }
                self.editor = Some(Editor::ProfileQuery(previous));
            }
            _ if key.code == KeyCode::Esc => return Ok(()),
            Editor::Quit => unreachable!("quit confirmation is handled before text input"),
            Editor::ProfileValue { field, mut cursor } => {
                self.message.clear();
                match key.code {
                    KeyCode::Enter => {
                        if let Err(error) = self.input.parse::<toml_edit::Value>() {
                            self.message = error.to_string();
                            self.editor = Some(Editor::ProfileValue { field, cursor });
                            return Ok(());
                        }
                        if self
                            .profiles
                            .as_ref()
                            .and_then(profiles::Browser::field)
                            .is_some_and(|original| {
                                original.key == field && original.value == self.input
                            })
                        {
                            self.draft.profile.remove(&field);
                        } else {
                            self.draft.profile.insert(field, self.input.clone());
                        }
                        self.resolve()?;
                        return Ok(());
                    }
                    KeyCode::Home => cursor = 0,
                    KeyCode::End => cursor = self.input.len(),
                    KeyCode::Left | KeyCode::Backspace => {
                        if let Some((previous, _)) = self.input[..cursor].char_indices().next_back()
                        {
                            if key.code == KeyCode::Backspace {
                                self.input.replace_range(previous..cursor, "");
                            }
                            cursor = previous;
                        }
                    }
                    KeyCode::Right | KeyCode::Delete => {
                        if let Some(ch) = self.input[cursor..].chars().next() {
                            let next = cursor + ch.len_utf8();
                            if key.code == KeyCode::Delete {
                                self.input.replace_range(cursor..next, "");
                            } else {
                                cursor = next;
                            }
                        }
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.input.clear();
                        cursor = 0;
                    }
                    KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.input.insert(cursor, ch);
                        cursor += ch.len_utf8();
                    }
                    _ => {}
                }
                self.editor = Some(Editor::ProfileValue { field, cursor });
            }
            Editor::Picker(mut picker) => {
                if key.code == KeyCode::Enter {
                    if let Some(&index) = picker.matches.get(picker.selected) {
                        let path = picker.options.swap_remove(index);
                        match picker.kind {
                            PickerKind::Groups => self.enter_group(path),
                            PickerKind::Profiles => {
                                let name = path.last().expect("profiles have names").clone();
                                if name != self.session.profile.name() {
                                    if self.has_unsaved_edits() {
                                        self.editor = Some(Editor::ConfirmSwitch(name));
                                    } else {
                                        self.switch_profile(name)?;
                                    }
                                }
                            }
                        }
                    } else {
                        self.editor = Some(Editor::Picker(picker));
                    }
                    return Ok(());
                }
                if key.code == KeyCode::Esc {
                    return Ok(());
                }
                match key.code {
                    KeyCode::Backspace => {
                        self.input.pop();
                        picker.filter(&self.input);
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.input.clear();
                        picker.filter(&self.input);
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.input.push(c);
                        picker.filter(&self.input);
                    }
                    _ => {
                        picker.selected =
                            move_index(picker.selected, picker.matches.len(), key.code)
                    }
                }
                self.editor = Some(Editor::Picker(picker));
            }
            Editor::Related { links, selected } => {
                if key.code == KeyCode::Enter {
                    if let Some(link) = links.get(selected) {
                        if let Some(current) = self.selected_name() {
                            self.remember(current);
                        }
                        self.focus_symbol(&link.name);
                    }
                } else {
                    let selected = move_index(selected, links.len(), key.code);
                    self.editor = Some(Editor::Related { links, selected });
                }
            }
            Editor::Choose { options, selected } => {
                if key.code != KeyCode::Enter {
                    let selected = move_index(selected, options.len(), key.code);
                    self.editor = Some(Editor::Choose { options, selected });
                    return Ok(());
                }
                let Some(name) = options.get(selected) else {
                    return Ok(());
                };
                if !self.catalog().get(name).is_some_and(|symbol| {
                    symbol["visibility"] != "n" && symbol.get("ownership").is_none()
                }) {
                    self.message = "This choice is no longer available.".into();
                    return Ok(());
                }
                if self.desired_choice(name) == Some(name.as_str()) {
                    return Ok(());
                }
                let previous = self.selected_name();
                let alternatives = self.catalog()[name]["choice"]["alternatives"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                for alternative in &alternatives {
                    self.draft.choices.remove(alternative);
                    if alternative != name {
                        self.draft.symbols.insert(alternative.clone(), None);
                    }
                }
                self.draft.choices.insert(name.clone(), alternatives);
                self.draft.symbols.insert(name.clone(), Some("y".into()));
                // Changed gains the other alternatives immediately, so restore focus by name.
                self.selected = self
                    .setting_position(name)
                    .or_else(|| previous.and_then(|name| self.setting_position(&name)))
                    .unwrap_or(0);
                self.resolve()?;
            }
            editor => {
                match key.code {
                    KeyCode::Enter => {
                        match editor {
                            Editor::Search => {
                                if !self.input.trim().is_empty() {
                                    self.filter = self.input.trim().to_owned();
                                    self.changed_only = false;
                                    self.history.clear();
                                    self.selected = 0;
                                    self.pane = Pane::List;
                                    self.scroll = 0;
                                    self.message.clear();
                                }
                            }
                            Editor::Value { name, pin } => {
                                if pin {
                                    let Ok(value) = self.input.parse::<u64>() else {
                                        self.message = "Enter an unsigned pin number.".into();
                                        self.editor = Some(Editor::Value { name, pin });
                                        return Ok(());
                                    };
                                    self.draft.pins.insert(name, value);
                                } else {
                                    let value = if self.catalog()[&name]["type"] == "string" {
                                        format!(
                                            "\"{}\"",
                                            self.input.replace('\\', "\\\\").replace('"', "\\\"")
                                        )
                                    } else {
                                        self.input.clone()
                                    };
                                    self.draft.symbols.insert(name, Some(value));
                                }
                                self.resolve()?;
                            }
                            _ => unreachable!(),
                        }
                        return Ok(());
                    }
                    KeyCode::Backspace => {
                        self.input.pop();
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.input.clear()
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.input.push(c)
                    }
                    _ => {}
                }
                self.editor = Some(editor);
            }
        }
        Ok(())
    }

    fn switch_profile(&mut self, name: String) -> Result<()> {
        self.editor = Some(Editor::Switching(name.clone()));
        self.sender
            .send(Work::SwitchProfile(self.revision, name))
            .map_err(|e| e.to_string())
    }

    fn activity(&self) -> Option<&'static str> {
        match &self.editor {
            Some(Editor::FindProfiles(_)) => Some("Finding product profiles"),
            Some(Editor::Switching(_)) => Some("Opening profile"),
            _ if self.saving => Some("Saving and preparing build inputs"),
            _ if self.pending && self.browsing_saved_menu() => {
                Some("Refreshing settings · search and browse available")
            }
            _ if self.pending && self.has_catalog() => Some("Resolving draft · you can keep editing"),
            _ if self.pending => Some("Loading NuttX settings"),
            _ if self.profiles.as_ref().is_some_and(profiles::Browser::waiting) => {
                Some("Comparing profile field")
            }
            _ => None,
        }
    }

    fn mouse(&mut self, event: MouseEvent) -> Result<bool> {
        let point = Position::new(event.column, event.row);
        let step = match event.kind {
            MouseEventKind::Down(MouseButton::Left) => 0,
            MouseEventKind::ScrollUp => -3,
            MouseEventKind::ScrollDown => 3,
            _ => return Ok(false),
        };
        if self.saving {
            return Ok(false);
        }
        let click = step == 0;
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let profile_query = matches!(self.editor, Some(Editor::ProfileQuery(_)));
        if let Some(editor) = self.editor.as_mut().filter(|_| !profile_query) {
            let popup = self.mouse_areas.popup;
            let (selected, length) = match editor {
                Editor::Picker(picker) => (&mut picker.selected, picker.matches.len()),
                Editor::Choose { options, selected } => (selected, options.len()),
                Editor::Related { links, selected } => (selected, links.len()),
                _ => return Ok(false),
            };
            if let Some(row) = popup.selection(point, step, *selected, length) {
                *selected = row;
                if click {
                    self.key(key(KeyCode::Enter))?;
                }
                return Ok(true);
            }
            return Ok(false);
        }
        if click && !profile_query {
            if let Some((_, code)) = self.mouse_areas.toolbar.iter().flatten()
                .find(|(area, _)| area.contains(point))
            {
                self.key(key(*code))?;
                return Ok(true);
            }
        }
        let list = self.mouse_areas.list;
        if self.profile_mode && !matches!(self.pane, Pane::Review) {
            if let Some(browser) = &mut self.profiles {
                if let Some(row) = list.selection(point, step, browser.selected, browser.length()) {
                    browser.selected = row;
                    if click && !profile_query {
                        browser.open_selection();
                    }
                    self.pane = Pane::List;
                    self.scroll = 0;
                    self.message.clear();
                    return Ok(true);
                }
            }
        } else if list.area.contains(point) {
            if let Some(row) = list.selection(point, step, self.selected, self.rows().len()) {
                self.selected = row;
                self.pane = Pane::List;
                self.scroll = 0;
                if click {
                    self.key(key(KeyCode::Enter))?;
                }
                return Ok(true);
            }
        }
        if self.mouse_areas.detail.contains(point) {
            if matches!(self.pane, Pane::List) && (self.profile_mode || self.has_catalog()) {
                self.pane = Pane::Detail;
            }
            self.scroll = self.scroll.saturating_add_signed(step);
            return Ok(true);
        }
        Ok(false)
    }

    fn key(&mut self, key: KeyEvent) -> Result<bool> {
        if matches!(self.editor, Some(Editor::Quit)) {
            match key.code {
                KeyCode::Char('y' | 'Y') => return Ok(true),
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('n' | 'N') => self.editor = None,
                _ => {}
            }
            return Ok(false);
        }
        if let Some(editor) = self.editor.take() {
            self.edited_input(editor, key)?;
            return Ok(false);
        }
        if self.saving {
            return Ok(false);
        }
        if key.code == KeyCode::F(3) {
            if self.retry {
                self.editor = Some(Editor::ProfileError(
                    "Retry syncing the saved profile from Review before switching.".into(),
                ));
            } else {
                self.input.clear();
                self.profile_query += 1;
                self.editor = Some(Editor::FindProfiles(self.profile_query));
                self.sender
                    .send(Work::FindProfiles(self.profile_query))
                    .map_err(|e| e.to_string())?;
            }
            return Ok(false);
        }
        if matches!(key.code, KeyCode::F(2) | KeyCode::F(4)) {
            let resolved = key.code == KeyCode::F(4);
            let changed = self.resolved_mode != resolved;
            self.profile_mode = changed || !self.profile_mode;
            self.resolved_mode = resolved && self.profile_mode;
            if changed || resolved {
                self.profiles = None;
            }
            self.pane = Pane::List;
            self.scroll = 0;
            self.message.clear();
            if self.resolved_mode && !self.retry {
                self.resolve()?;
            } else if self.profile_mode {
                self.load_profiles();
            }
            return Ok(false);
        }
        let quitting = key.code == KeyCode::Char('q')
            || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL));
        if self.profile_mode && !matches!(self.pane, Pane::Review) && !quitting {
            self.profile_key(key)?;
            return Ok(false);
        }
        match key.code {
            KeyCode::Char('q' | 'c')
                if key.code == KeyCode::Char('q')
                    || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if !self.has_unsaved_edits() {
                    return Ok(true);
                }
                self.editor = Some(Editor::Quit);
            }
            _ if !self.has_catalog()
                && !matches!(
                    key.code,
                    KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
                ) => {}
            KeyCode::Esc | KeyCode::Left => {
                if matches!(self.pane, Pane::Review) {
                    self.pane = Pane::Detail;
                } else if let Some(previous) = self.history.pop() {
                    self.filter = previous.filter;
                    self.group = previous.group;
                    self.changed_only = previous.changed_only;
                    match self.setting_position(&previous.selected) {
                        Some(position) => self.selected = position,
                        None => {
                            self.selected = 0;
                            self.pane = Pane::List;
                        }
                    }
                } else if !matches!(self.pane, Pane::List) {
                    self.pane = Pane::List;
                } else if !self.filter.is_empty() || self.changed_only {
                    let selected = self.selected_name();
                    self.filter.clear();
                    self.changed_only = false;
                    self.selected = selected
                        .and_then(|name| self.setting_position(&name))
                        .unwrap_or(0);
                } else if let Some(group) = self.group.pop() {
                    self.selected = self
                        .rows()
                        .iter()
                        .position(|row| matches!(row, Row::Group(name) if name == &group))
                        .unwrap_or(0);
                } else {
                    self.message = "At all settings. Press q to quit.".into();
                }
                self.scroll = 0;
            }
            KeyCode::Char('/') => {
                self.input.clear();
                self.editor = Some(Editor::Search);
            }
            KeyCode::Char('g') => {
                let picker = Picker::new(PickerKind::Groups, self.groups(), &self.group);
                self.input.clear();
                self.editor = Some(Editor::Picker(picker));
            }
            KeyCode::Char('z') if matches!(self.pane, Pane::List) => {
                let selected = self.selected_row();
                self.show_hidden = !self.show_hidden;
                self.restore_visible_group();
                self.selected = self
                    .rows()
                    .iter()
                    .position(|row| Some(row) == selected.as_ref())
                    .unwrap_or(0);
            }
            KeyCode::Char('c') => {
                self.changed_only = !self.changed_only;
                self.filter.clear();
                self.group.clear();
                self.history.clear();
                self.selected = 0;
                self.scroll = 0;
                self.pane = Pane::List;
                self.message.clear();
            }
            KeyCode::Char('t') if !matches!(self.pane, Pane::Review) => {
                self.technical = !self.technical;
                self.pane = Pane::Detail;
                self.scroll = 0;
            }
            KeyCode::Char('S') => self.save()?,
            KeyCode::Char('r') => {
                self.pane = Pane::Review;
                self.scroll = 0;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.pane = match self.pane {
                    Pane::List => Pane::Detail,
                    Pane::Detail => Pane::List,
                    Pane::Review => Pane::List,
                };
                self.scroll = 0;
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End => {
                if matches!(self.pane, Pane::List) {
                    self.selected = move_index(self.selected, self.rows().len(), key.code);
                } else {
                    let delta = if matches!(key.code, KeyCode::PageDown | KeyCode::PageUp) {
                        12
                    } else {
                        1
                    };
                    self.scroll = match key.code {
                        KeyCode::Home => 0,
                        KeyCode::End => u16::MAX,
                        KeyCode::Down | KeyCode::PageDown => self.scroll.saturating_add(delta),
                        _ => self.scroll.saturating_sub(delta),
                    };
                }
            }
            KeyCode::Enter | KeyCode::Right if !matches!(self.pane, Pane::Review) => {
                match self.selected_row() {
                    Some(Row::Group(group)) => {
                        let mut path = self.group.clone();
                        path.push(group);
                        self.enter_group(path);
                    }
                    Some(Row::Setting(_))
                        if key.code == KeyCode::Enter && matches!(self.pane, Pane::List) =>
                    {
                        self.pane = Pane::Detail;
                        self.scroll = 0;
                    }
                    Some(Row::Setting(name)) if key.code == KeyCode::Enter => {
                        let pin = self.session.pin_owner(&name).is_ok();
                        self.edit(name, pin)?;
                    }
                    _ => {}
                }
            }
            KeyCode::Char(' ' | 'd' | 'p') if !matches!(self.pane, Pane::Review) => {
                if let Some(name) = self.selected_name() {
                    match key.code {
                        KeyCode::Char('d') => {
                            if self.retry {
                                self.message =
                                    "Sources are saved. Retry sync in Review before editing."
                                        .into();
                            } else if self.baseline.is_none() {
                                self.message =
                                    "Wait for NuttX to load the current settings.".into();
                            } else {
                                if self.session.pin_owner(&name).is_ok() {
                                    self.draft.pins.remove(&name);
                                    if self.setting_position(&name).is_none() {
                                        self.remember(name.clone());
                                        self.focus_symbol(&name);
                                    }
                                } else {
                                    if let Some(alternatives) = self.draft.choices.remove(&name) {
                                        for alternative in alternatives {
                                            self.draft.symbols.remove(&alternative);
                                        }
                                    }
                                    self.draft.symbols.insert(name, None);
                                }
                                self.resolve()?;
                            }
                        }
                        KeyCode::Char('p') => {
                            let links = self.index.links(&name, &self.catalog()[&name]);
                            if links.is_empty() {
                                self.message =
                                    "No direct references in the loaded Kconfig model.".into();
                            } else {
                                self.editor = Some(Editor::Related { links, selected: 0 });
                            }
                        }
                        KeyCode::Char(' ') => {
                            let pin = self.session.pin_owner(&name).is_ok();
                            self.edit(name, pin)?;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Ok(false)
    }

    fn load_profiles(&mut self) {
        if self.profiles.is_none() && self.resolved_mode {
            if !self.pending {
                if let Some(preview) = &self.preview {
                    let layers = nxrs_build::config_edit::resolved_layers(&preview.report);
                    self.profiles = Some(profiles::Browser::new(layers));
                }
            }
        } else if self.profiles.is_none() {
            match self.session.profile_layers() {
                Ok(layers) => {
                    let browser = profiles::Browser::new(layers);
                    let browser = match nxrs_build_support::schema::discover(&self.session.root, Some(&self.session.profile), None) {
                        Ok(options) => browser.with_discovery(options),
                        Err(_) => browser, // Basic field help remains available from the schema.
                    };
                    self.profiles = Some(browser);
                }
                Err(error) => self.message = error,
            }
        }
    }

    fn profile_key(&mut self, key: KeyEvent) -> Result<()> {
        if matches!(key.code, KeyCode::Char('r' | 'S')) {
            return self.save();
        }
        self.load_profiles();
        let Some(browser) = &mut self.profiles else {
            if key.code == KeyCode::Esc {
                self.profile_mode = false;
                self.resolved_mode = false;
            }
            return Ok(());
        };
        match key.code {
            KeyCode::Esc | KeyCode::Left => {
                self.profile_mode = browser.back();
                if !self.profile_mode && self.resolved_mode {
                    self.resolved_mode = false;
                    self.profiles = None;
                }
                self.pane = Pane::List;
                self.message.clear();
                self.scroll = 0;
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End => {
                if browser.show_effect || matches!(self.pane, Pane::Detail) {
                    self.scroll =
                        move_index(usize::from(self.scroll), usize::from(u16::MAX), key.code)
                            as u16;
                } else {
                    browser.selected = move_index(browser.selected, browser.length(), key.code);
                    self.scroll = 0;
                    self.message.clear();
                }
            }
            KeyCode::Tab | KeyCode::BackTab if !browser.show_effect => {
                self.pane = if matches!(self.pane, Pane::Detail) { Pane::List } else { Pane::Detail };
            }
            KeyCode::Char('/' | 'f') if !browser.show_effect => {
                let layer = if key.code == KeyCode::Char('f') {
                    let Some(layer) = browser.current_layer() else {
                        self.message = "Select a layer or search result to filter its file.".into();
                        return Ok(());
                    };
                    Some(layer)
                } else {
                    None
                };
                self.message.clear();
                self.pane = Pane::List;
                self.scroll = 0;
                self.editor = Some(Editor::ProfileQuery(
                    browser.begin_query(layer, &self.draft),
                ));
            }
            KeyCode::Enter | KeyCode::Right if browser.can_open() => {
                browser.open_selection();
                self.pane = Pane::List;
                self.scroll = 0;
            }
            KeyCode::Enter | KeyCode::Char(' ') if !browser.show_effect => {
                if let Some(field) = browser.field().filter(|field| field.editable) {
                    if self.retry || self.baseline.is_none() {
                        self.message =
                            "Profile edits are available after the native configuration loads."
                                .into();
                    } else {
                        self.input = self
                            .draft
                            .profile
                            .get(&field.key)
                            .unwrap_or(&field.value)
                            .clone();
                        self.editor = Some(Editor::ProfileValue {
                            field: field.key.clone(),
                            cursor: self.input.len(),
                        });
                    }
                }
            }
            KeyCode::Char('i') if !browser.show_effect && !self.resolved_mode => {
                if let Some(field) = browser.field().map(|field| field.key.clone()) {
                    if self.draft.profile.contains_key(&field) {
                        browser.show_effect = true;
                        self.scroll = 0;
                        if browser
                            .effect
                            .as_ref()
                            .is_none_or(|(current, _)| *current != field)
                        {
                            browser.effect = Some((field.clone(), None));
                            self.sender
                                .send(Work::Compare(self.revision, field, self.draft.clone()))
                                .map_err(|error| error.to_string())?;
                        }
                    } else {
                        self.message =
                            "Edit this value to compare its effective NuttX changes.".into();
                    }
                }
            }
            KeyCode::Char('d') if !browser.show_effect && !self.retry && !self.resolved_mode => {
                if let Some(field) = browser.field() {
                    if self.draft.profile.remove(&field.key).is_some() {
                        self.resolve()?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn render(&mut self, frame: &mut Frame) {
        self.mouse_areas = mouse::Areas::default();
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(3),
        ])
        .split(frame.area());
        let board = value_string(&self.session.profile.data["board"]);
        let counts = self
            .preview
            .as_ref()
            .map(|preview| {
                format!(
                    "Source edits: {} · Native changes: {} · Problems: {}",
                    preview.authored.len(),
                    self.impact.as_ref().map_or(0, presentation::Impact::len),
                    self.problems().len() + usize::from(self.save_error.is_some()),
                )
            })
            .unwrap_or_default();
        let activity = self.activity();
        let status = if let Some(activity) = activity {
            activity
        } else if self.retry {
            "Saved; sync failed"
        } else if self.save_error.is_some() {
            "Save failed · r Review problems"
        } else if !self.problems().is_empty() {
            if self.stale_catalog() {
                "Resolution failed · showing last resolved values · r Review"
            } else if !self.has_catalog() {
                "Configuration unavailable"
            } else {
                "Draft invalid · r Review problems"
            }
        } else if self.draft.is_empty() {
            "No pending edits"
        } else {
            &counts
        };
        let location = if self.resolved_mode {
            "Resolved configuration".into()
        } else if self.profile_mode {
            "NXRS profile layers".into()
        } else if !self.filter.is_empty() {
            "Search all NuttX settings".into()
        } else if self.group.is_empty() {
            if self.show_hidden {
                "NuttX menu · all prompts".into()
            } else {
                "NuttX menu".into()
            }
        } else {
            format!("NuttX menu › {}", self.group.join(" › "))
        };
        let mut toolbar = Line::default();
        let separator = " · ";
        let mut column = 0;
        let actions = [
            ("F3 Switch profile", KeyCode::F(3)),
            ("F4 Resolved", KeyCode::F(4)),
            (if self.profile_mode && !self.resolved_mode { "F2 NuttX" } else { "F2 Profiles" }, KeyCode::F(2)),
            ("← Back", KeyCode::Left),
            ("/ Search", KeyCode::Char('/')),
            ("r Review", KeyCode::Char('r')),
        ];
        for (target, (name, key)) in self.mouse_areas.toolbar.iter_mut().zip(actions) {
            let label = Span::styled(name, syntax::accent(
                Style::default().add_modifier(Modifier::UNDERLINED),
                Color::LightCyan,
            ));
            let width = label.width() as u16;
            if column + width > areas[0].width {
                break;
            }
            *target = Some((
                Rect::new(areas[0].x + column, areas[0].y + 2, width, 1).intersection(areas[0]),
                key,
            ));
            column += width + separator.chars().count() as u16;
            toolbar.spans.extend([label, Span::raw(separator)]);
        }
        toolbar.spans.push(Span::styled(location, Style::default().add_modifier(Modifier::DIM)));
        let status = if activity.is_some() {
            let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
            Line::from(vec![
                Span::styled(frames[frame.count() % frames.len()], syntax::accent(
                    Style::default().add_modifier(Modifier::BOLD), Color::LightYellow,
                )),
                Span::raw(format!(" {status}…")),
            ])
        } else {
            Line::raw(status.to_owned())
        };
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(vec![
                    Span::styled("NXRS config", Style::default().add_modifier(Modifier::BOLD)),
                    Span::raw(format!(
                        " · {} / {} · {board}",
                        self.session.app.bin,
                        self.session.profile.name()
                    )),
                ]),
                status,
                toolbar,
            ]),
            areas[0],
        );
        let body = areas[1];
        let detail_title = if matches!(self.selected_row(), Some(Row::Group(_))) {
            "Group"
        } else if self.stale_catalog() && !self.browsing_saved_menu() {
            "Setting · last resolved values"
        } else {
            "Setting"
        };
        if matches!(self.pane, Pane::Review) && !self.saving {
            self.paragraph(frame, body, "Review", self.review(), true);
        } else if self.profile_mode && !self.saving {
            if let Some(browser) = &self.profiles {
                if browser.show_effect {
                    let text = browser
                        .effect
                        .as_ref()
                        .and_then(|(_, result)| result.clone())
                        .unwrap_or_else(|| "Resolving this field's NuttX changes…".into());
                    self.paragraph(frame, body, "NuttX effect of this field", text, true);
                } else {
                    let editing_query = matches!(self.editor, Some(Editor::ProfileQuery(_)));
                    let table_focused = matches!(self.pane, Pane::List);
                    let (list, inspector) = browser.render(
                        frame,
                        body,
                        &self.draft,
                        (self.editor.is_none() && table_focused) || editing_query,
                        editing_query,
                    );
                    self.mouse_areas.list = list;
                    let details = browser.inspection(&self.session.root, &self.draft);
                    self.paragraph(frame, inspector, "Inspector", details, !table_focused);
                }
            } else {
                let title = if self.resolved_mode { "Resolved configuration" } else { "Profile layers" };
                let message = if self.resolved_mode && self.pending {
                    "Resolving the current profile and Cargo components…".into()
                } else {
                    self.message.clone()
                };
                self.paragraph(frame, body, title, message, true);
            }
        } else if !self.has_catalog() && self.pending {
            self.paragraph(
                frame,
                body,
                "Loading NuttX settings",
                "Search and groups will be available after NuttX resolves this profile.".into(),
                true,
            );
        } else if !self.has_catalog() && !self.problems().is_empty() {
            let problems = self
                .problems()
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n\n");
            self.paragraph(frame, body, "Configuration unavailable", problems, true);
        } else if self.saving {
            self.paragraph(frame, body, "Save & sync", "Saving reviewed sources and preparing build inputs…\n\nPlease wait for the result before continuing.".into(), true);
        } else if frame.area().width >= 105 {
            let columns = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(54), Constraint::Percentage(46)])
                .split(body);
            self.list(frame, columns[0]);
            self.paragraph(
                frame,
                columns[1],
                detail_title,
                self.detail(),
                matches!(self.pane, Pane::Detail),
            );
        } else if matches!(self.pane, Pane::List) {
            self.list(frame, body);
        } else {
            self.paragraph(frame, body, detail_title, self.detail(), true);
        }
        let shortcuts = self.shortcuts();
        let status = self
            .message
            .lines()
            .next()
            .filter(|line| !line.is_empty())
            .or_else(|| self.problems().iter().find_map(Value::as_str))
            .unwrap_or("");
        let status = if self.saving || self.editor.is_some() {
            ""
        } else {
            status
        };
        frame.render_widget(Paragraph::new(format!("{shortcuts}\n{status}")), areas[2]);
        if let Some(editor) = &self.editor {
            if matches!(editor, Editor::ProfileQuery(_)) {
                return;
            }
            let map = matches!(editor, Editor::Related { .. });
            let width = body.width.saturating_sub(8).min(if map { 104 } else { 74 });
            let height = body.height.min(match editor {
                Editor::Related { links, .. } => (links.len() + 5).clamp(7, 22) as u16,
                Editor::Picker(Picker { kind: PickerKind::Profiles, .. }) => 20,
                Editor::ProfileError(_) => 16,
                _ => 12,
            });
            let popup = Rect::new(
                body.x + (body.width - width) / 2,
                body.y + (body.height - height) / 2,
                width,
                height,
            );
            frame.render_widget(ratatui::widgets::Clear, popup);
            if let Editor::Picker(picker) = editor {
                if picker.kind == PickerKind::Profiles {
                    self.mouse_areas.popup = render_profile_picker(
                        frame, popup, picker, &self.input, self.session.profile.name(),
                    );
                    return;
                }
            }
            let (title, contents) = match editor {
                Editor::ProfileQuery(_) => unreachable!("profile queries render inline"),
                Editor::Quit => (
                    "Discard unsaved edits?",
                    "Your requested source changes have not been saved.\n\nEnter / Esc  Keep editing\ny            Discard and quit".to_owned(),
                ),
                Editor::FindProfiles(_) => ("Switch profile", "Finding NuttX profiles…".into()),
                Editor::ConfirmSwitch(name) => (
                    "Open another profile?",
                    format!("Open {name} and discard this draft once it loads?\n\nEnter / Esc  Keep editing\ny            Open profile"),
                ),
                Editor::Switching(name) => (
                    "Switch profile",
                    format!("Resolving {name}…\n\nThe current profile stays open until this succeeds."),
                ),
                Editor::ProfileError(error) => (
                    "Could not switch profile",
                    format!("{error}\n\nEnter / Esc  Close"),
                ),
                Editor::Search => (
                    "Search all native settings",
                    format!("{}▏\n\nSearch prompts or CONFIG_ names.\nEnter Search · Esc Cancel", self.input),
                ),
                Editor::Picker(picker) => {
                    self.mouse_areas.popup = mouse::Rows::new(popup, 1, 2, picker.matches.len(), picker.selected);
                    let rows = self.mouse_areas.popup.visible().map(|index| {
                        let path = &picker.options[picker.matches[index]];
                        let marker = if index == picker.selected { ">" } else { " " };
                        format!("{marker} {}", group_label(path))
                    }).collect::<Vec<_>>().join("\n");
                    let rows = if rows.is_empty() { "No matching groups.".to_owned() } else { rows };
                    (
                        "Native groups",
                        format!("{}▏\n{rows}\n↑↓ Choose · Enter Browse · Esc Cancel", self.input),
                    )
                },
                Editor::Value { name, .. } => (
                    "Edit value",
                    format!(
                        "CONFIG_{name}\n{}▏\nEnter Preview · Ctrl-U Clear · Esc Cancel",
                        self.input
                    ),
                ),
                Editor::ProfileValue { field, cursor } => {
                    let mut value = self.input.clone();
                    value.insert(*cursor, '▏');
                    frame.render_widget(
                        Paragraph::new(vec![
                            Line::from(field.label()),
                            syntax::line(&value, Style::default()),
                            Line::from(self.message.lines().next().unwrap_or("").to_owned()),
                        ]).wrap(Wrap { trim: false }).block(pane_block("Edit TOML value", true)),
                        popup,
                    );
                    return;
                }
                Editor::Choose { options, selected } => {
                    self.mouse_areas.popup = mouse::Rows::new(popup, 0, 0, options.len(), *selected);
                    let rows = self.mouse_areas.popup.visible()
                        .map(|index| {
                            let name = &options[index];
                            let symbol = &self.catalog()[name];
                            let state = if symbol.get("ownership").is_some() {
                                " · owned"
                            } else if symbol["visibility"] == "n" {
                                " · unavailable"
                            } else {
                                ""
                            };
                            format!(
                                "{} [{}{}] {} · CONFIG_{}",
                                if index == *selected { ">" } else { " " },
                                value_string(&symbol["effective"]),
                                state,
                                prompt(symbol),
                                name,
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    ("Choose a value", rows)
                }
                Editor::Related { links, selected } => {
                    let title = self.selected_name().unwrap_or_default();
                    self.mouse_areas.popup = mouse::Rows::new(popup, 2, 1, links.len(), *selected);
                    let rows = self.mouse_areas.popup.visible()
                        .map(|position| {
                            let link = &links[position];
                            let symbol = &self.catalog()[&link.name];
                            let label = prompt(symbol);
                            let marker = if position == *selected { ">" } else { " " };
                            let value = value_string(&symbol["effective"]);
                            let state = if symbol.get("ownership").is_some() {
                                format!("{value} · owned")
                            } else {
                                value.to_owned()
                            };
                            let name = if label.is_empty() {
                                format!("CONFIG_{}", link.name)
                            } else {
                                label.to_owned()
                            };
                            format!("{marker} {:<17} [{state}] {name}", link.relation.label())
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    (
                        "Relationship map",
                        format!("CONFIG_{title} · {} direct references\n\n{rows}", links.len()),
                    )
                }
            };
            let contents = if matches!(
                editor,
                Editor::Choose { .. } | Editor::Related { .. } | Editor::Value { .. }
            ) {
                Text::from(
                    contents
                        .lines()
                        .map(|line| syntax::line(line, Style::default()))
                        .collect::<Vec<_>>(),
                )
            } else {
                Text::from(contents)
            };
            let paragraph = Paragraph::new(contents).block(pane_block(title, true));
            let paragraph = if matches!(editor, Editor::ConfirmSwitch(_) | Editor::Switching(_) | Editor::ProfileError(_)) {
                paragraph.wrap(Wrap { trim: false })
            } else {
                paragraph
            };
            frame.render_widget(paragraph, popup);
        }
    }

    fn list(&mut self, frame: &mut Frame, area: Rect) {
        let active = matches!(self.pane, Pane::List) && self.editor.is_none();
        let rows = self.rows();
        let show_state = area.width >= 43;
        self.mouse_areas.list = mouse::Rows::new(area, 1, 0, rows.len(), self.selected);
        let visible = self.mouse_areas.list.visible()
            .map(|index| {
                let selected = index == self.selected;
                let name = match &rows[index] {
                    Row::Setting(name) => name,
                    Row::Group(group) => return table::row(
                        selected, false, [Cell::from(format!("▸ {group}"))],
                    ),
                };
                let symbol = &self.catalog()[name];
                let changed = self.requested(name);
                let requested = self
                    .pending
                    .then(|| {
                        self.draft
                            .symbols
                            .get(name)
                            .map(|value| Cow::Borrowed(value.as_deref().unwrap_or("inherit")))
                            .or_else(|| {
                                self.draft
                                    .pins
                                    .get(name)
                                    .map(|value| Cow::Owned(value.to_string()))
                            })
                    })
                    .flatten();
                let (state, state_style) = if requested.is_some() {
                    ("Pending", syntax::accent(Style::default(), Color::LightYellow))
                } else if symbol.get("ownership").is_some() {
                    ("Owned", syntax::accent(Style::default(), Color::LightBlue))
                } else if !catalog::visible_at(symbol, self.menu_context()) {
                    ("Unavailable", Style::default().add_modifier(Modifier::DIM))
                } else {
                    ("", Style::default())
                };
                let label = catalog::prompt_at(symbol, self.menu_context());
                let value = requested
                    .as_deref()
                    .or_else(|| symbol["effective"].as_str());
                let effective = match (symbol["type"].as_str(), value) {
                    (Some("bool" | "tristate"), Some("y")) => "On",
                    (Some("bool" | "tristate"), Some("n")) => "Off",
                    (Some("tristate"), Some("m")) => "Module",
                    _ => value.unwrap_or(""),
                };
                let label = if label.is_empty() {
                    Cell::from(syntax::line(&format!("CONFIG_{name}"), Style::default()))
                } else {
                    Cell::from(label.to_owned())
                };
                let value = if self.browsing_saved_menu() {
                    Cell::default()
                } else {
                    Cell::from(syntax::value(effective))
                };
                let state = Cell::from(state).style(state_style);
                table::row(selected, changed, [label, value, state])
            })
            .collect::<Vec<_>>();
        let mut title = if self.changed_only {
            format!("Changed ({}) · * requested edit", rows.len())
        } else if !self.filter.is_empty() {
            format!("Search {} ({})", self.filter, rows.len())
        } else if !self.group.is_empty() {
            self.group.last().cloned().unwrap_or_default()
        } else {
            "Groups and settings".into()
        };
        if self.browsing_saved_menu() {
            title.push_str(" · last opened");
        } else if self.stale_catalog() {
            title.push_str(" · last resolved");
        }
        let block = pane_block(&title, active);
        if rows.is_empty() {
            let message = if self.changed_only {
                "No requested edits.\n\nc or Esc  All settings"
            } else {
                "No settings match this view.\n\n/ Search all settings\ng Browse native groups\nEsc Clear filters"
            };
            frame.render_widget(Paragraph::new(message).block(block), area);
            return;
        }
        let widths = [
            table::MARK,
            Constraint::Min(8),
            Constraint::Length(if area.width >= 33 { 12 } else { 6 }),
            Constraint::Length(if show_state { 11 } else { 0 }),
        ];
        let header = table::header(["Setting", "Value", if show_state { "State" } else { "" }]);
        frame.render_widget(Table::new(visible, widths).header(header).block(block), area);
    }

    fn menu_context(&self) -> Option<&[String]> {
        (self.filter.is_empty() && !self.changed_only).then_some(&self.group)
    }

    fn paragraph(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        body: String,
        active: bool,
    ) {
        let block = pane_block(title, active && self.editor.is_none());
        let inner = block.inner(area);
        self.mouse_areas.detail = inner;
        let lines = body
            .lines()
            .enumerate()
            .map(|(index, line)| {
                let prominent = index == 0
                    || matches!(
                        line,
                        "Help"
                            | "Problems to resolve"
                            | "Your source edits"
                            | "Saved source edits"
                            | "Effective changes by NuttX group"
                            | "Resulting native changes"
                    );
                let style = if prominent {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                if let Some((label, value)) = line.split_once(": ").filter(|(label, _)| {
                    matches!(*label, "Current value" | "Pending request" | "Value" | "Saved value")
                }) {
                    let mut spans = vec![Span::styled(format!("{label}: "), style)];
                    spans.extend(syntax::value(value).spans);
                    Line::from(spans)
                } else if line.contains("CONFIG_") || line.contains(" → ") {
                    syntax::line(line, style)
                } else {
                    Line::styled(line.to_owned(), style)
                }
            })
            .collect::<Vec<_>>();
        let paragraph = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false });
        // Measure without the block using its inner width, so borders are
        // accounted for exactly once and scroll is in wrapped display rows.
        let maximum = paragraph
            .line_count(inner.width)
            .saturating_sub(inner.height as usize);
        self.scroll = self.scroll.min(maximum.min(u16::MAX as usize) as u16);
        frame.render_widget(paragraph.scroll((self.scroll, 0)).block(block), area);
    }

    fn detail(&self) -> String {
        if let Some(Row::Group(group)) = self.selected_row() {
            let mut path = self.group.clone();
            path.push(group.clone());
            let rows = self.index.group(&path, self.show_hidden);
            let settings = rows.iter().filter(|row| row.setting().is_some()).count();
            return format!(
                "{group}\n\n{} subgroups · {settings} settings in this menu",
                rows.len() - settings,
            );
        }
        if self.browsing_saved_menu() {
            return "Current values and details will appear after NuttX resolves this profile."
                .into();
        }
        let Some(name) = self.selected_name() else {
            return "Search for a native setting with /.".into();
        };
        presentation::detail(
            &name,
            self.catalog(),
            &self.draft,
            self.technical,
            self.session.pin_owner(&name).is_ok(),
            self.menu_context(),
        )
    }

    fn shortcuts(&self) -> &'static str {
        if self.saving {
            return "Saving and preparing… Please wait.\nSources and build inputs are being synchronized.";
        }
        if let Some(editor) = &self.editor {
            return match editor {
                Editor::Quit => "y Discard and quit  Enter/Esc Keep editing\nPreviously saved changes remain.",
                Editor::Picker(picker) => match picker.kind {
                    PickerKind::Groups => "Type Filter groups  ↑↓ Move  Enter Browse\nCtrl-U Clear  Esc Cancel",
                    PickerKind::Profiles => "Type Filter by profile or board  ↑↓ Move  Enter Open\nCtrl-U Clear  Esc Cancel",
                },
                Editor::FindProfiles(_) => "Finding profiles…  Esc Cancel",
                Editor::ConfirmSwitch(_) => "y Open profile  Enter/Esc Keep editing",
                Editor::Switching(_) => "Resolving the selected profile…",
                Editor::ProfileError(_) => "Enter/Esc Close",
                Editor::Search => "Type Search prompts or CONFIG_ names\nEnter Search all settings  Ctrl-U Clear  Esc Cancel",
                Editor::Value { .. } => "Type Native value  Enter Preview\nCtrl-U Clear  Esc Cancel",
                Editor::ProfileValue { .. } => "←→ Move  Ctrl-U Clear  Enter Preview  Esc Cancel",
                Editor::ProfileQuery(_) => "↑↓ Move  Enter Keep results  Ctrl-U Clear  Esc Cancel",
                Editor::Related { .. } => "↑↓ Move  Enter Follow reference  Esc Back\n← Points into this setting  → Points to another setting",
                Editor::Choose { .. } => "↑↓ Move  Enter Select value\nEsc Cancel",
            };
        }
        if self.resolved_mode && !matches!(self.pane, Pane::Review) {
            return "↑↓ Move  Enter Open  / Search  Tab Inspector  ← Back  F2 Profiles  F4 Close";
        }
        if self.profile_mode && !matches!(self.pane, Pane::Review) {
            return if self
                .profiles
                .as_ref()
                .is_some_and(|browser| browser.show_effect)
            {
                "↑↓ Scroll  Esc Back  r Review draft  F2 NuttX"
            } else {
                "↑↓ Move/scroll  Tab Inspector  Enter Open  / Search  f Filter layer\nSpace Edit  d Reset  i Compare  ← Back  r Review  F2 NuttX  q Quit"
            };
        }
        if !self.has_catalog() && !matches!(self.pane, Pane::Review) {
            return if self.pending {
                "F2 Profiles  q Quit"
            } else {
                "↑↓ Scroll  F2 Profiles  q Quit"
            };
        }
        if self.browsing_saved_menu() && !matches!(self.pane, Pane::Review) {
            return "↑↓ Move  Enter Open  ← Back  / Search  g Find group  q Quit";
        }
        if matches!(self.pane, Pane::List) && matches!(self.selected_row(), Some(Row::Group(_))) {
            return "↑↓ Move  Enter/→ Open group  ← Back  / Search  g Find group\nz Show/hide unavailable  c Changed  r Review  q Quit";
        }
        match self.pane {
            Pane::Review if self.retry => "↑↓ Scroll  S Retry sync\nTab Settings  Esc Back  q Quit",
            Pane::Review if self.pending => "↑↓ Scroll  Resolving draft · Save unavailable\nTab Settings  Esc Back  q Quit",
            Pane::Review if !self.problems().is_empty() => "↑↓ Scroll  Resolve problems before saving\nTab Settings  Esc Back  q Quit",
            Pane::Review => "↑↓ Scroll  S Save & sync\nTab Settings  Esc Back  q Quit",
            Pane::List if self.retry || self.baseline.is_none() => "↑↓ Move  Enter Details  ← Back  / Search  g Find group\nc Changed  p Relationships  r Review  q Quit",
            Pane::List => "↑↓ Move  Enter Details  Space Edit  ← Back  / Search  g Find group\nz Show/hide unavailable  c Changed  p Relationships  r Review  q Quit",
            Pane::Detail if self.retry || self.baseline.is_none() => "↑↓ Scroll  p Relationships  t Technical details\nTab Settings  / Search  g Find group  r Review  Esc Back  q Quit",
            Pane::Detail => "↑↓ Scroll  Enter/Space Edit  p Relationships  d Reset  t Technical\nTab Settings  / Search  g Find group  r Review  Esc Back  q Quit",
        }
    }

    fn browsing_saved_menu(&self) -> bool {
        self.baseline.is_none() && self.last_resolved.is_some()
    }

    fn review(&self) -> String {
        presentation::review(
            self.preview.as_ref(),
            self.impact.as_ref(),
            self.save_error.as_deref(),
            self.pending,
            self.retry,
        )
    }
}

fn effective_values(report: &Value) -> Value {
    let symbols = report["symbols"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, symbol)| (name.clone(), json!({"effective": symbol["effective"]})))
        .collect::<serde_json::Map<_, _>>();
    json!({"symbols": symbols})
}

fn pane_block(title: &str, active: bool) -> Block<'static> {
    let mut style = Style::default();
    if active {
        style = style.add_modifier(Modifier::BOLD);
        if std::env::var_os("NO_COLOR").is_none() {
            style = style.fg(Color::Cyan);
        }
    }
    Block::default()
        .title(Line::styled(
            format!(" {}{title} ", if active { "▶ " } else { "" }),
            style,
        ))
        .borders(Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(style)
}

fn render_profile_picker(
    frame: &mut Frame,
    area: Rect,
    picker: &Picker,
    input: &str,
    current: &str,
) -> mouse::Rows {
    let block = pane_block("NuttX product profiles", true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [filter, list, help] = Layout::vertical([
        Constraint::Length(1), Constraint::Min(0), Constraint::Length(1),
    ]).areas(inner);
    frame.render_widget(Paragraph::new(format!("Filter  {input}▏")), filter);
    frame.render_widget(Paragraph::new("↑↓ Move · Enter Open · Esc Cancel"), help);
    let visible = mouse::Rows::new(area, 2, 1, picker.matches.len(), picker.selected);
    if picker.matches.is_empty() {
        frame.render_widget(Paragraph::new("No matching profiles."), list);
        return visible;
    }
    let rows = visible.visible().filter_map(|index| {
        let [board, name] = picker.options[picker.matches[index]].as_slice() else { return None };
        let state = if name == current { "Current" } else { "" };
        Some(table::row(index == picker.selected, false, [
            Cell::from(name.clone()), Cell::from(board.clone()), Cell::from(state),
        ]))
    });
    let widths = [table::MARK, Constraint::Fill(6), Constraint::Fill(5), Constraint::Length(7)];
    frame.render_widget(Table::new(rows, widths).header(table::header(["Profile", "Board", ""])), list);
    visible
}

fn group_label(path: &[String]) -> String {
    match path.split_last() {
        None => "All groups".into(),
        Some((leaf, [])) => leaf.to_owned(),
        Some((leaf, parents)) => format!("{leaf} · {}", parents.join(" › ")),
    }
}

fn move_index(index: usize, length: usize, key: KeyCode) -> usize {
    match key {
        KeyCode::Up => index.saturating_sub(1),
        KeyCode::PageUp => index.saturating_sub(12),
        KeyCode::Down => (index + 1).min(length.saturating_sub(1)),
        KeyCode::PageDown => (index + 12).min(length.saturating_sub(1)),
        KeyCode::Home => 0,
        KeyCode::End => length.saturating_sub(1),
        _ => index,
    }
}

fn prompt(symbol: &Value) -> &str {
    symbol["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|node| node["prompt"].as_str())
        .unwrap_or("")
}

fn value_string(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn unquote_request(value: &str) -> String {
    let Some(value) = value
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
    else {
        return value.to_owned();
    };
    // Pending string requests use Kconfig quoting, which permits raw tabs.
    let mut chars = value.chars();
    let mut text = String::new();
    while let Some(ch) = chars.next() {
        text.push(if ch == '\\' {
            chars.next().unwrap_or(ch)
        } else {
            ch
        });
    }
    text
}

pub fn describe(name: &str, symbol: &Value) -> String {
    let value = value_string(&symbol["effective"]);
    let visibility = match value_string(&symbol["visibility"]) {
        "n" => "no visible prompt",
        "m" => "module",
        _ => "visible",
    };
    let mut lines = vec![
        format!("CONFIG_{name}  {}", prompt(symbol)),
        format!(
            "Effective {value:?} · {} · {visibility}",
            value_string(&symbol["type"])
        ),
    ];
    if let Some(assignable) = symbol["assignable"]
        .as_array()
        .filter(|values| !values.is_empty())
    {
        lines.push(format!(
            "Legal assignments {}",
            assignable
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(owner) = symbol["ownership"]["owner"].as_str() {
        lines.push(format!(
            "Owned by {owner} {}",
            value_string(&symbol["ownership"]["source"])
        ));
    }
    let requires = &symbol["requires"];
    if requires["expression"] == "y" {
        lines.push("Requires no additional conditions".into());
    } else {
        lines.push(format!(
            "Requires {} ({})",
            value_string(&requires["expression"]),
            value_string(&requires["value"])
        ));
    }
    let mut potential = Vec::new();
    for (field, label, inactive_label) in [
        ("enabled_by", "Enabled by", "Potential selectors (inactive)"),
        (
            "implied_by",
            "Suggested by",
            "Potential suggestions (inactive)",
        ),
    ] {
        if let Some(entries) = symbol[field].as_array() {
            let mut inactive = Vec::new();
            for entry in entries {
                let active = |value: &Value| matches!(value.as_str(), Some("m" | "y"));
                if !active(&entry["value"]) || !active(&entry["when"]["value"]) {
                    inactive.push(format!(
                        "CONFIG_{} ({}; condition {})",
                        value_string(&entry["symbol"]),
                        value_string(&entry["value"]),
                        value_string(&entry["when"]["value"])
                    ));
                } else {
                    lines.push(format!(
                        "{label} CONFIG_{} ({}) when {} ({})",
                        value_string(&entry["symbol"]),
                        value_string(&entry["value"]),
                        value_string(&entry["when"]["expression"]),
                        value_string(&entry["when"]["value"])
                    ));
                }
            }
            if !inactive.is_empty() {
                potential.push(format!("{inactive_label}: {}", inactive.join(", ")));
            }
        }
    }
    if let Some(defaults) = symbol["defaults"].as_array() {
        for default in defaults {
            lines.push(format!(
                "Default {} when {} ({})",
                value_string(&default["value"]),
                value_string(&default["when"]["expression"]),
                value_string(&default["when"]["value"])
            ));
        }
    }
    if let Some(ranges) = symbol["ranges"].as_array() {
        for range in ranges {
            lines.push(format!(
                "Range {}–{} when {} ({})",
                value_string(&range["min"]),
                value_string(&range["max"]),
                value_string(&range["when"]["expression"]),
                value_string(&range["when"]["value"])
            ));
        }
    }
    if let Some(choice) = symbol.get("choice") {
        let names = choice["alternatives"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "Choice {} · selected {} · {names}",
            value_string(&choice["name"]),
            value_string(&choice["selected"])
        ));
    }
    if let Some(provenance) = symbol["provenance"].as_array() {
        for (index, row) in provenance.iter().enumerate() {
            lines.push(format!(
                "{} {} · {}{}",
                value_string(&row["kind"]),
                value_string(&row["value"]),
                value_string(&row["source"]),
                if index + 1 < provenance.len() {
                    " (superseded)"
                } else {
                    ""
                }
            ));
        }
    }
    let mut help = Vec::new();
    if let Some(nodes) = symbol["locations"].as_array() {
        for node in nodes {
            let menu = node["menu"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" › ");
            lines.push(format!(
                "Location {menu}  ({}:{})",
                value_string(&node["file"]),
                node["line"]
            ));
            if let Some(prompt_condition) = node["prompt_condition"]["expression"].as_str() {
                if node["prompt_condition"] != symbol["requires"] {
                    lines.push(format!(
                        "Prompt visible when {prompt_condition} ({})",
                        value_string(&node["prompt_condition"]["value"])
                    ));
                }
            }
            if let Some(text) = node["help"].as_str() {
                help.push(text);
            }
        }
    }
    lines.extend(potential);
    for text in help {
        lines.push(format!("\nHelp\n{text}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxrs_build::{
        build::{App, Options},
        profile::Profile,
        TempDir,
    };
    use ratatui::backend::TestBackend;
    use serde_json::json;

    fn screen() -> (Screen, mpsc::Receiver<Work>, TempDir) {
        let temp = TempDir::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.clone();
        let source = root.join("profile.toml");
        std::fs::write(&source, "name = \"fixture\"\nboard = \"sim:nsh\"\n").unwrap();
        let manifest = root.join("Cargo.toml");
        std::fs::write(
            &manifest,
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let app = App::load(&manifest, None).unwrap();
        let profile = Profile::from_data(json!({"name":"fixture","board":"sim:nsh"}), vec![source]);
        let session = Session::new(
            root.clone(),
            app,
            profile,
            root.join("out"),
            Options::default(),
        )
        .unwrap();
        let (sender, receiver) = mpsc::channel();
        (
            Screen {
                session: Arc::new(session),
                sender,
                draft: Draft::default(),
                revision: 1,
                profile_query: 0,
                pending: true,
                saving: false,
                retry: false,
                preview: None,
                baseline: None,
                last_resolved: None,
                index: Index::default(),
                impact: None,
                profiles: None,
                profile_mode: false,
                resolved_mode: false,
                show_hidden: false,
                filter: String::new(),
                group: Vec::new(),
                changed_only: false,
                technical: false,
                selected: 0,
                pane: Pane::List,
                editor: None,
                input: String::new(),
                message: String::new(),
                save_error: None,
                scroll: 0,
                history: Vec::new(),
                mouse_areas: mouse::Areas::default(),
            },
            receiver,
            temp,
        )
    }

    fn symbol(prompt: &str, effective: &str, visibility: &str) -> Value {
        json!({
            "type":"bool", "effective":effective, "visibility":visibility,
            "assignable":["n","y"],
            "locations":[{"prompt":prompt,"menu":[],"file":"Kconfig","line":1}],
            "requires":{"expression":"y","value":"y"}, "prerequisites":[]
        })
    }

    fn preview(symbols: Value) -> Preview {
        let mut preview = problem(String::new());
        preview.report = json!({"symbols":symbols,"problems":[]});
        preview
    }

    fn render(screen: &mut Screen, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| screen.render(frame)).unwrap();
        terminal.backend().to_string()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn resolved_view_browses_effective_packages_without_editing_them() {
        let (mut screen, requests, _) = screen();
        screen.accept(Resolved::Preview(1, preview(json!({"NET": symbol("Network", "y", "y")}))));
        let authored = FieldKey {
            source: screen.session.profile.sources.last().unwrap().clone(),
            path: vec!["hal".into(), "ble".into()],
            index: None,
        };
        screen.draft.profile.insert(authored.clone(), "\"nuttx\"".into());
        screen.key(key(KeyCode::F(4))).unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::Preview(2, _, true)));
        let mut resolved = preview(json!({"NET": symbol("Network", "y", "y")}));
        resolved.report["resolved-profile"] = json!({"hal":{"ble":"nuttx"}, "setting-sources":{"hal.ble": authored.source}});
        resolved.report["dependency_resolution"] = json!({"status":"resolved","package_features":{"fixture v0.1.0":["probe"]}});
        screen.accept(Resolved::Preview(2, resolved));
        assert!(render(&mut screen, 120, 30).contains("Cargo components"));
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.key(key(KeyCode::Char('d'))).unwrap();
        screen.key(key(KeyCode::Char('i'))).unwrap();
        assert!(screen.draft.profile.contains_key(&authored));
        assert!(requests.try_recv().is_err());
        screen.key(key(KeyCode::Esc)).unwrap();
        screen.key(key(KeyCode::Esc)).unwrap();
        screen.key(key(KeyCode::Down)).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        let table = render(&mut screen, 120, 30);
        assert!(table.contains("fixture v0.1.0") && table.contains("probe"));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        assert!(screen.editor.is_none());
        screen.key(key(KeyCode::F(4))).unwrap();
        assert!(!screen.profile_mode && screen.profiles.is_none());
    }

    #[test]
    fn mouse_targets_the_drawn_rows_and_respects_open_popups() {
        let (mut screen, requests, _) = screen();
        let click = |x, y| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        let loading = render(&mut screen, 120, 30);
        assert!(loading.lines().nth(1).unwrap().contains("⠋ Loading NuttX settings"));

        let mut setting = symbol("Wireless radio", "y", "y");
        setting["locations"][0]["menu"] = json!(["Connectivity"]);
        screen.accept(Resolved::Preview(1, preview(json!({"RADIO":setting}))));
        render(&mut screen, 120, 30);
        assert!(!screen.mouse(click(2, 4)).unwrap());
        screen.mouse(click(2, 5)).unwrap();
        assert_eq!(screen.group, ["Connectivity"]);
        render(&mut screen, 120, 30);
        screen.mouse(click(2, 5)).unwrap();
        assert!(matches!(screen.pane, Pane::Detail));
        assert!(screen.draft.is_empty());

        render(&mut screen, 120, 30);
        screen.mouse(click(2, 2)).unwrap();
        let Work::FindProfiles(query) = requests.try_recv().unwrap() else {
            panic!("profile button did not open the picker");
        };
        screen.accept(Resolved::Profiles(query, Ok(vec![("other".into(), "board:nsh".into())])));
        render(&mut screen, 120, 30);
        assert!(!screen.mouse(click(2, 4)).unwrap());
        let rows = screen.mouse_areas.popup.area;
        assert!(!screen.mouse(click(rows.x, rows.y - 1)).unwrap());
        assert!(!screen.mouse(click(rows.x, rows.y + 2)).unwrap());
        screen.mouse(click(rows.x, rows.y + 1)).unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::SwitchProfile(1, name) if name == "other"));
    }

    #[test]
    fn resolution_preserves_symbol_identity_when_the_visible_list_changes() {
        let (mut screen, requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({
                "A":symbol("Dependent A","y","y"),
                "B":symbol("Parent B","y","y"), "C":symbol("Unrelated C","n","y")
            })),
        ));
        screen.selected = 1;
        screen.edit("B".into(), false).unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::Preview(2, _, false)));
        screen.accept(Resolved::Preview(
            2,
            preview(json!({
                "A":symbol("Dependent A","n","n"),
                "B":symbol("Parent B","n","y"), "C":symbol("Unrelated C","n","y")
            })),
        ));
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
        assert_eq!(screen.selected, 0);

        // If the focused item itself disappears, keep its unavailable detail.
        screen.accept(Resolved::Preview(
            2,
            preview(json!({
                "A":symbol("Dependent A","y","y"), "B":symbol("Parent B","y","y")
            })),
        ));
        screen.selected = 0;
        screen.accept(Resolved::Preview(
            2,
            preview(json!({
                "A":symbol("Dependent A","n","n"), "B":symbol("Parent B","n","y")
            })),
        ));
        assert_eq!(screen.selected_name().as_deref(), Some("A"));
        assert!(matches!(screen.pane, Pane::Detail));
        assert!(screen.message.contains("now unavailable"));
        screen.key(key(KeyCode::Esc)).unwrap();
        assert!(screen.filter.is_empty());
        assert!(matches!(screen.pane, Pane::List));
    }

    #[test]
    fn search_and_groups_open_only_after_the_initial_catalog_loads() {
        let (mut screen, _requests, _temp) = screen();
        for shortcut in ['/', 'g'] {
            screen.key(key(KeyCode::Char(shortcut))).unwrap();
            assert!(screen.editor.is_none());
        }
        let rendered = render(&mut screen, 80, 24);
        assert!(rendered.contains("Loading NuttX settings"));
        assert!(!rendered.contains("No settings match"));

        let mut setting = symbol("Bluetooth support", "y", "y");
        setting["locations"][0]["menu"] = json!(["Wireless", "Bluetooth"]);
        screen.accept(Resolved::Preview(1, preview(json!({"BT":setting}))));
        screen.key(key(KeyCode::Char('g'))).unwrap();
        for character in "bluetooth".chars() {
            screen.key(key(KeyCode::Char(character))).unwrap();
        }
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.group, ["Wireless", "Bluetooth"]);
        assert_eq!(screen.names(), ["BT"]);

        screen.key(key(KeyCode::Char('/'))).unwrap();
        screen.input = "config_bt".into();
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.group, ["Wireless", "Bluetooth"]);
        assert_eq!(screen.names(), ["BT"]);
    }

    #[test]
    fn saved_menu_supports_navigation_while_values_and_edits_wait_for_resolution() {
        let (mut screen, requests, _temp) = screen();
        let mut setting = symbol("Bluetooth support", "test value", "y");
        setting["locations"][0]["menu"] = json!(["Wireless", "Bluetooth"]);
        let symbols = json!({"BT": setting});
        let cached = browse::snapshot(&symbols).unwrap();
        assert!(cached["BT"].get("effective").is_none());
        screen.accept(Resolved::Menu(cached));
        let rendered = render(&mut screen, 120, 24);
        assert!(rendered.contains("▸ Wireless"));
        assert!(rendered.contains("Refreshing settings"));
        assert!(!rendered.contains("test value"));
        screen.key(key(KeyCode::Char('g'))).unwrap();
        for character in "bluetooth".chars() {
            screen.key(key(KeyCode::Char(character))).unwrap();
        }
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.group, ["Wireless", "Bluetooth"]);
        screen.key(key(KeyCode::Char('/'))).unwrap();
        screen.input = "config_bt".into();
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.edit("BT".into(), false).unwrap();
        assert!(screen.editor.is_none());
        assert!(screen.draft.symbols.is_empty());
        assert!(requests.try_recv().is_err());

        screen.accept(Resolved::Preview(1, preview(symbols)));
        assert_eq!(screen.selected_name().as_deref(), Some("BT"));
        assert_eq!(screen.catalog()["BT"]["effective"], "test value");
        assert!(!screen.browsing_saved_menu());
    }

    #[test]
    fn opening_menu_drops_groups_that_disappear_after_resolution() {
        let (mut screen, _requests, _temp) = screen();
        let mut setting = symbol("Old setting", "n", "y");
        setting["locations"][0]["menu"] = json!(["Old group"]);
        screen.accept(Resolved::Menu(
            browse::snapshot(&json!({"OLD": setting})).unwrap(),
        ));
        screen.group = vec!["Old group".into()];
        screen.key(key(KeyCode::Char('g'))).unwrap();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"NEW": symbol("New setting", "y", "y")})),
        ));
        assert!(screen.editor.is_none());
        assert!(screen.group.is_empty());
        assert_eq!(screen.names(), ["NEW"]);
    }

    #[test]
    fn initial_errors_are_visible_and_later_errors_label_the_last_resolved_values() {
        let (mut screen, _requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            problem("missing required tool: olddefconfig".into()),
        ));
        for shortcut in ['/', 'g'] {
            screen.key(key(KeyCode::Char(shortcut))).unwrap();
            assert!(screen.editor.is_none());
        }
        for (width, height) in [(80, 24), (126, 34)] {
            let rendered = render(&mut screen, width, height);
            assert!(rendered.contains("Configuration unavailable"));
            assert!(rendered.contains("missing required tool: olddefconfig"));
            assert!(!rendered.contains("No pending edits"));
        }
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"B":symbol("Parent B","y","y")})),
        ));
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"B":symbol("Parent B","n","y")})),
        ));
        screen.accept(Resolved::Preview(
            1,
            problem("invalid pin collision".into()),
        ));
        let rendered = render(&mut screen, 80, 24);
        assert!(rendered.contains("Resolution failed"));
        assert!(rendered.contains("last resolved values"));
        assert!(rendered.contains("invalid pin collision"));
        assert_eq!(screen.catalog()["B"]["effective"], "n");
        assert_eq!(
            screen.baseline.as_ref().unwrap()["symbols"]["B"]["effective"],
            "y"
        );
    }

    #[test]
    fn inactive_selectors_and_implications_are_potential_relationships() {
        let mut selected = symbol("Derived target", "n", "n");
        selected["enabled_by"] = json!([
            {"symbol":"OFF","value":"n","when":{"expression":"y","value":"y"}},
            {"symbol":"BLOCKED","value":"y","when":{"expression":"CONFIG_GATE","value":"n"}},
            {"symbol":"ON","value":"y","when":{"expression":"y","value":"y"}}
        ]);
        selected["implied_by"] = json!([
            {"symbol":"SUGGESTION","value":"n","when":{"expression":"y","value":"y"}}
        ]);
        let detail = describe("TARGET", &selected);
        assert!(detail.contains("Enabled by CONFIG_ON (y)"));
        assert!(!detail.contains("Enabled by CONFIG_OFF"));
        assert!(!detail.contains("Enabled by CONFIG_BLOCKED"));
        assert!(!detail.contains("Suggested by CONFIG_SUGGESTION"));
        assert!(detail.contains("Potential selectors (inactive): CONFIG_OFF (n; condition y)"));
        assert!(detail.contains("Potential suggestions (inactive): CONFIG_SUGGESTION"));
    }

    #[test]
    fn scrolling_reaches_wrapped_help_and_review_at_both_layout_widths() {
        let (mut screen, _requests, _temp) = screen();
        // Ordinary help lines wrap in the split view. A final marker verifies
        // reachability without reproducing the widget's wrapping algorithm.
        let help = format!("{}\nEND OF HELP", "An ordinary help line explains board initialization and dependency behavior in detail.\n".repeat(40));
        let mut setting = symbol("Long native help", "n", "y");
        setting["locations"][0]["help"] = json!(help);
        screen.accept(Resolved::Preview(1, preview(json!({"LONG":setting}))));
        screen.pane = Pane::Detail;
        for (width, height) in [(80, 24), (105, 24), (126, 34)] {
            screen.scroll = u16::MAX;
            assert!(render(&mut screen, width, height).contains("END OF HELP"));
            let bottom = screen.scroll;
            assert!(bottom > 0 && bottom < u16::MAX);
            screen.key(key(KeyCode::Up)).unwrap();
            render(&mut screen, width, height);
            assert_eq!(screen.scroll, bottom - 1);
        }
        screen.pane = Pane::Review;
        screen.save_error = Some(format!("{}\nEND OF ERROR", "A long native diagnostic includes source paths, requested values, dependencies and effective values.\n".repeat(30)));
        screen.scroll = u16::MAX;
        assert!(render(&mut screen, 80, 24).contains("END OF ERROR"));
    }

    #[test]
    fn save_refreshes_the_session_and_baseline_before_the_next_edit() {
        let (mut screen, requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"B":symbol("Parent B","y","y")})),
        ));
        screen.draft.symbols.insert("B".into(), Some("n".into()));
        let mut saved = preview(json!({"B":symbol("Parent B","n","y")}));
        saved.authored.push("saved source edit".into());
        saved.edits.insert(
            screen.session.root.join("fixture.conf"),
            "CONFIG_B=n\n".into(),
        );
        let refreshed = Arc::new(
            Session::new(
                screen.session.root.clone(),
                screen.session.app.clone(),
                screen.session.profile.clone(),
                screen.session.out.clone(),
                screen.session.options.clone(),
            )
            .unwrap(),
        );
        screen.accept(Resolved::Save {
            revision: 1,
            preview: saved,
            result: Ok(Arc::clone(&refreshed)),
            published: true,
        });
        assert!(Arc::ptr_eq(&screen.session, &refreshed));
        assert!(screen.draft.symbols.is_empty());
        assert!(screen.preview.as_ref().unwrap().edits.is_empty());
        assert!(screen.preview.as_ref().unwrap().authored.is_empty());
        assert_eq!(
            screen.baseline.as_ref().unwrap()["symbols"]["B"]["effective"],
            "n"
        );
        screen.edit("B".into(), false).unwrap();
        assert_eq!(screen.draft.symbols["B"].as_deref(), Some("y"));
        assert!(matches!(requests.try_recv().unwrap(), Work::Preview(2, _, false)));
    }

    #[test]
    fn sync_failure_preserves_the_reviewed_draft_and_session_for_retry() {
        let (mut screen, requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"B":symbol("Parent B","n","y")})),
        ));
        let original = Arc::clone(&screen.session);
        screen.draft.symbols.insert("B".into(), Some("n".into()));
        let mut pending = screen.preview.take().unwrap();
        pending.authored.push("reviewed source edit".into());
        screen.accept(Resolved::Save {
            revision: 1,
            preview: pending,
            result: Err("preparation failed".into()),
            published: true,
        });
        assert!(Arc::ptr_eq(&original, &screen.session));
        assert!(screen.retry);
        assert_eq!(
            screen.preview.as_ref().unwrap().authored,
            ["reviewed source edit"]
        );
        assert!(screen.review().contains("preparation failed"));
        screen.edit("B".into(), false).unwrap();
        assert_eq!(screen.draft.symbols["B"].as_deref(), Some("n"));
        screen.key(key(KeyCode::F(4))).unwrap();
        assert!(requests.try_recv().is_err());
        screen.pane = Pane::Review;
        screen.save().unwrap();
        let Work::Save(_, preview, true) = requests.try_recv().unwrap() else {
            panic!("retry must preserve the reviewed preview");
        };
        assert_eq!(preview.authored, ["reviewed source edit"]);
    }

    #[test]
    fn repeated_toggles_use_the_pending_value_and_ignore_an_older_result() {
        let (mut screen, requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"B":symbol("Parent B","y","y")})),
        ));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        assert!(render(&mut screen, 80, 24).lines().any(|line| line.contains("Off") && line.contains("Pending")));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        assert!(render(&mut screen, 80, 24).lines().any(|line| line.contains("On") && line.contains("Pending")));
        assert_eq!(screen.revision, 3);
        assert!(matches!(requests.try_recv().unwrap(), Work::Preview(2, _, false)));
        let Work::Preview(3, newest, false) = requests.try_recv().unwrap() else {
            panic!("expected latest draft");
        };
        assert_eq!(newest.symbols["B"].as_deref(), Some("y"));
        screen.accept(Resolved::Preview(
            2,
            preview(json!({"B":symbol("Parent B","n","y")})),
        ));
        assert!(screen.pending);
        assert_eq!(screen.catalog()["B"]["effective"], "y");
        screen.save().unwrap();
        screen.save().unwrap();
        assert!(requests.try_recv().is_err());
        screen.accept(Resolved::Preview(
            3,
            preview(json!({"B":symbol("Parent B","y","y")})),
        ));
        assert!(!screen.pending);
    }

    #[test]
    fn choosing_the_previous_alternative_can_replace_a_pending_reset() {
        let (mut screen, requests, _temp) = screen();
        let mut preferred = symbol("Preferred", "y", "y");
        preferred["choice"] = json!({"selected":"A","alternatives":["A","B"]});
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":preferred,"B":symbol("Default","n","y")})),
        ));
        screen.key(key(KeyCode::Char('d'))).unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::Preview(2, _, false)));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        let Work::Preview(3, draft, false) = requests.try_recv().unwrap() else {
            panic!("expected explicit choice after reset");
        };
        assert_eq!(draft.symbols["A"].as_deref(), Some("y"));
        assert!(draft.symbols["B"].is_none());
        screen.key(key(KeyCode::Char('d'))).unwrap();
        let Work::Preview(4, reset, false) = requests.try_recv().unwrap() else {
            panic!("expected reset after explicit choice");
        };
        assert!(reset.choices.is_empty());
        assert!(!reset.symbols.contains_key("B"));
        assert!(reset.symbols["A"].is_none());
    }

    #[test]
    fn choice_popup_cannot_apply_a_value_that_became_unavailable() {
        let (mut screen, requests, _temp) = screen();
        let mut preferred = symbol("Preferred", "y", "y");
        preferred["choice"] = json!({"selected":"A","alternatives":["A","B"]});
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":preferred,"B":symbol("Optional","n","y")})),
        ));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        screen.key(key(KeyCode::Down)).unwrap();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":preferred,"B":symbol("Optional","n","n")})),
        ));
        screen.key(key(KeyCode::Enter)).unwrap();
        assert!(requests.try_recv().is_err());
        assert!(screen.draft.is_empty());
    }

    #[test]
    fn reopening_a_pending_text_edit_preserves_native_string_escaping() {
        let (mut screen, _requests, _temp) = screen();
        let mut text = symbol("Text", "original", "y");
        text["type"] = json!("string");
        text["assignable"] = json!([]);
        screen.accept(Resolved::Preview(1, preview(json!({"TEXT":text}))));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        let input = "some\t\"text\"\\path";
        screen.input = input.into();
        screen.key(key(KeyCode::Enter)).unwrap();
        let request = screen.draft.symbols["TEXT"].clone();
        screen.key(key(KeyCode::Char(' '))).unwrap();
        assert_eq!(screen.input, input);
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.draft.symbols["TEXT"], request);
    }

    #[test]
    fn escape_leaves_review_before_returning_through_prerequisite_history() {
        let (mut screen, _requests, _temp) = screen();
        let mut dependent = symbol("Dependent A", "n", "y");
        dependent["prerequisites"] = json!(["B"]);
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":dependent,"B":symbol("Parent B","n","y")})),
        ));
        screen.key(key(KeyCode::Char('p'))).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
        assert_eq!(screen.history.len(), 1);
        screen.key(key(KeyCode::Char('r'))).unwrap();
        assert!(matches!(screen.pane, Pane::Review));

        screen.key(key(KeyCode::Esc)).unwrap();
        assert!(matches!(screen.pane, Pane::Detail));
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
        assert_eq!(screen.filter, "CONFIG_B");
        assert_eq!(screen.history.len(), 1);

        screen.key(key(KeyCode::Esc)).unwrap();
        assert_eq!(screen.selected_name().as_deref(), Some("A"));
        assert!(screen.filter.is_empty());
        assert!(screen.history.is_empty());
    }

    #[test]
    fn prompts_and_prerequisite_state_are_visible_before_raw_names() {
        let (mut screen, _requests, _temp) = screen();
        let mut parent = symbol("Parent subsystem", "n", "y");
        parent["ownership"] = json!({"owner":"resources.bus","source":"profile.toml"});
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"LONG_NATIVE_SYMBOL_NAME":parent})),
        ));
        let list = render(&mut screen, 80, 24);
        assert!(list.contains("Parent subsystem") && !list.contains("CONFIG_LONG_NATIVE_SYMBOL_NAME"));
        screen.key(key(KeyCode::Enter)).unwrap();
        assert!(render(&mut screen, 80, 24).contains("CONFIG_LONG_NATIVE_SYMBOL_NAME"));
        screen.editor = Some(Editor::Related {
            links: vec![Link {
                relation: catalog::Relation::ConditionInput,
                name: "LONG_NATIVE_SYMBOL_NAME".into(),
            }],
            selected: 0,
        });
        let popup = render(&mut screen, 80, 24);
        assert!(popup.contains("[n · owned] Parent subsystem"));
    }

    #[test]
    fn search_is_global_and_escape_returns_without_discarding_the_draft() {
        let (mut screen, _requests, _temp) = screen();
        let mut a = symbol("Debug assertions", "y", "y");
        a["locations"][0]["menu"] = json!(["Build", "Debug"]);
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":a,"B":symbol("Network support","n","y")})),
        ));
        screen.draft.symbols.insert("A".into(), Some("n".into()));
        screen.group = vec!["Build".into(), "Debug".into()];
        screen.changed_only = true;
        screen.key(key(KeyCode::Char('/'))).unwrap();
        screen.input = "network".into();
        screen.key(key(KeyCode::Esc)).unwrap();
        assert_eq!(screen.group, ["Build", "Debug"]);
        assert!(screen.changed_only);
        screen.key(key(KeyCode::Char('/'))).unwrap();
        screen.input = "network".into();
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.names(), ["B"]);
        assert_eq!(screen.group, ["Build", "Debug"]);
        assert!(!screen.changed_only);
        assert!(!screen.key(key(KeyCode::Esc)).unwrap());
        assert!(screen.filter.is_empty());
        assert_eq!(screen.names(), ["A"]);
        assert!(!screen.key(key(KeyCode::Esc)).unwrap());
        assert_eq!(screen.draft.symbols["A"].as_deref(), Some("n"));
    }

    #[test]
    fn native_groups_match_all_locations_and_whole_path_components() {
        let (mut screen, _requests, _temp) = screen();
        let mut a = symbol("Shared setting", "n", "n");
        a["locations"] = json!([
            {"prompt":"Shared setting","menu":["System","Logging"]},
            {"prompt":"Alternative location","menu":["Drivers","Serial"]}
        ]);
        let mut b = symbol("Other group", "y", "y");
        b["locations"][0]["menu"] = json!(["Systematic"]);
        let mut internal = symbol("Internal selector", "y", "n");
        internal["locations"] = json!([{"prompt":null, "menu":["System","Logging"]}]);
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":a,"B":b,"INTERNAL":internal})),
        ));
        assert_eq!(
            screen.groups(),
            [Vec::<String>::new(), vec!["Systematic".into()]]
        );
        screen.key(key(KeyCode::Char('z'))).unwrap();
        screen.key(key(KeyCode::Char('g'))).unwrap();
        assert!(!screen.shortcuts().contains("q Quit"));
        assert!(screen.shortcuts().contains("Enter Browse"));
        for c in "logging".chars() {
            screen.key(key(KeyCode::Char(c))).unwrap();
        }
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.group, ["System", "Logging"]);
        assert_eq!(screen.names(), ["A"]); // Hidden members remain discoverable.
        screen.key(key(KeyCode::Left)).unwrap();
        assert_eq!(screen.selected_row(), Some(Row::Group("Logging".into())));
        screen.key(key(KeyCode::Left)).unwrap();
        assert_eq!(screen.selected_row(), Some(Row::Group("System".into())));
        screen.key(key(KeyCode::Up)).unwrap();
        screen.key(key(KeyCode::Right)).unwrap();
        assert_eq!(screen.group, ["Drivers"]);
        assert_eq!(screen.selected_row(), Some(Row::Group("Serial".into())));
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.names(), ["A"]);
        assert!(render(&mut screen, 120, 24).contains("Alternative location"));
        assert!(!render(&mut screen, 120, 24).contains("Shared setting"));
        assert_eq!(
            screen.index.search("CONFIG_INTERNAL")[0].setting(),
            Some("INTERNAL")
        );
        screen.key(key(KeyCode::Char('g'))).unwrap();
        screen.key(key(KeyCode::Char('z'))).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(screen.editor, Some(Editor::Picker(_))));
        assert!(render(&mut screen, 80, 24).contains("No matching groups"));
        screen.key(key(KeyCode::Esc)).unwrap();
        assert_eq!(screen.group, ["Drivers", "Serial"]);
    }

    #[test]
    fn profile_fields_preview_and_compare_on_the_worker() {
        let (mut screen, requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"DEBUG":symbol("Debug","n","y")})),
        ));
        let field = FieldKey {
            source: screen.session.root.join("board.overlay.toml"),
            path: vec!["kconfig".into(), "values".into(), "DEBUG".into()],
            index: None,
        };
        screen.profiles = Some(profiles::Browser::new(vec![
            nxrs_build::config_edit::Layer {
                path: field.source.clone(),
                kind: "Overlay",
                fields: vec![
                    nxrs_build::config_edit::Field {
                        key: FieldKey {
                            source: field.source.clone(), path: vec!["extends".into()], index: None,
                        },
                        value: "\"base\"".into(), editable: false,
                    },
                    nxrs_build::config_edit::Field {
                        key: field.clone(),
                        value: "false".into(),
                        editable: true,
                    },
                ],
            },
        ]));
        screen.key(key(KeyCode::F(2))).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        assert!(render(&mut screen, 100, 25).contains("Sections · board.overlay.toml"));
        screen.key(key(KeyCode::Down)).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        let inspected = render(&mut screen, 80, 25);
        assert!(inspected.contains("Native request · CONFIG_DEBUG"));
        assert!(inspected.contains("kconfig.values.DEBUG"));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        screen.input = "true".into();
        screen.key(key(KeyCode::Enter)).unwrap();
        let Work::Preview(2, draft, false) = requests.try_recv().unwrap() else {
            panic!("profile edit must resolve with the other draft edits");
        };
        assert_eq!(draft.profile[&field], "true");
        screen.key(key(KeyCode::Char('i'))).unwrap();
        let Work::Compare(2, compared, draft) = requests.try_recv().unwrap() else {
            panic!("comparison must resolve the selected field on the worker");
        };
        assert_eq!(compared, field);
        assert_eq!(draft.profile[&field], "true");
        screen.accept(Resolved::Compared(2, field, "CONFIG_DEBUG: n → y".into()));
        assert!(render(&mut screen, 100, 25).contains("CONFIG_DEBUG: n → y"));
        assert!(screen.pending, "isolated comparison must not admit saving");
    }

    #[test]
    fn profile_filter_stays_in_one_layer_and_search_edits_the_matching_source() {
        let (mut screen, requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"BLUETOOTH_STACK":symbol("Bluetooth stack","2048","y")})),
        ));
        let make_layer = |name, kind, value: &str| {
            let path = screen.session.root.join(name);
            nxrs_build::config_edit::Layer {
                path: path.clone(),
                kind,
                fields: vec![nxrs_build::config_edit::Field {
                    key: FieldKey {
                        source: path,
                        path: vec!["kconfig".into(), "values".into(), "BLUETOOTH_STACK".into()],
                        index: None,
                    },
                    value: value.to_owned(),
                    editable: true,
                }],
            }
        };
        let base = make_layer("base.toml", "Profile", "2048");
        let overlay = make_layer("radio.overlay.toml", "Overlay", "3072");
        let field = overlay.fields[0].key.clone();
        screen.profiles = Some(profiles::Browser::new(vec![base, overlay]));
        screen.key(key(KeyCode::F(2))).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.key(key(KeyCode::Char('f'))).unwrap();
        for ch in "3072".chars() {
            screen.key(key(KeyCode::Char(ch))).unwrap();
        }
        assert!(render(&mut screen, 100, 25).contains("No profile fields match"));
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.key(key(KeyCode::Char('/'))).unwrap();
        for ch in "CONFIG_BLUETOOTH_STACK radio.overlay".chars() {
            screen.key(key(KeyCode::Char(ch))).unwrap();
        }
        let live = render(&mut screen, 100, 25);
        assert!(live.contains("3072") && live.contains("radio.overlay.toml"));
        assert!(!live.contains("2048"));
        screen.key(key(KeyCode::Esc)).unwrap();
        assert!(render(&mut screen, 100, 25).contains("No profile fields match"));
        screen.key(key(KeyCode::Char('/'))).unwrap();
        for ch in "config_bluetooth_stack".chars() {
            screen.key(key(KeyCode::Char(ch))).unwrap();
        }
        screen.key(key(KeyCode::Down)).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.key(key(KeyCode::Char('/'))).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        screen.key(key(KeyCode::Char(' '))).unwrap();
        screen.input = "4096".into();
        screen.key(key(KeyCode::Enter)).unwrap();
        let Work::Preview(2, draft, false) = requests.try_recv().unwrap() else {
            panic!("editing a search result must resolve the draft");
        };
        assert_eq!(draft.profile.len(), 1);
        assert_eq!(draft.profile[&field], "4096");
        assert_eq!(
            screen.profiles.as_ref().unwrap().field().unwrap().key,
            field
        );
        let draft_result = render(&mut screen, 100, 25);
        assert!(
            draft_result.contains("4096")
                && draft_result.contains("radio.overlay.toml")
        );
        screen.key(key(KeyCode::Esc)).unwrap();
        assert!(render(&mut screen, 100, 25).contains("Sections · base.toml"));
        screen.key(key(KeyCode::Enter)).unwrap();
        assert!(render(&mut screen, 100, 25).contains("2048"));
    }

    #[test]
    fn relationship_map_follows_conditions_and_selects_in_both_directions() {
        let (mut screen, _requests, _temp) = screen();
        let mut a = symbol("Parent", "n", "y");
        let mut b = symbol("Conditional", "n", "n");
        a["enabled_by"] =
            json!([{"symbol":"B","value":"n","when":{"expression":"CONFIG_C","value":"n"}}]);
        b["prerequisites"] = json!(["A", "C"]);
        b["requires"] = json!({"expression":"CONFIG_A || !CONFIG_C","value":"n"});
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":a,"B":b,"C":symbol("Mode","y","y")})),
        ));
        screen.key(key(KeyCode::Char('p'))).unwrap();
        let map = render(&mut screen, 120, 30);
        assert!(map.contains("← May select it"));
        assert!(map.contains("→ Referenced by"));
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
        assert!(screen.detail().contains("CONFIG_A || !CONFIG_C"));
        screen.key(key(KeyCode::Char('p'))).unwrap();
        let map = render(&mut screen, 80, 24);
        assert!(map.contains("← Condition input"));
        assert!(map.contains("→ May select"));
        screen.key(key(KeyCode::Esc)).unwrap();
        screen.key(key(KeyCode::Esc)).unwrap();
        assert_eq!(screen.selected_name().as_deref(), Some("A"));
    }

    #[test]
    fn prerequisite_back_restores_group_and_changed_views_after_review() {
        for changed in [false, true] {
            let (mut screen, _requests, _temp) = screen();
            let mut a = symbol("Dependent", "n", "y");
            a["prerequisites"] = json!(["B"]);
            a["locations"][0]["menu"] = json!(["Debug"]);
            screen.accept(Resolved::Preview(
                1,
                preview(json!({"A":a,"B":symbol("Parent","n","y")})),
            ));
            screen.group = if changed {
                Vec::new()
            } else {
                vec!["Debug".into()]
            };
            let previous_group = screen.group.clone();
            screen.changed_only = changed;
            screen.draft.symbols.insert("A".into(), None);
            screen.key(key(KeyCode::Char('p'))).unwrap();
            screen.key(key(KeyCode::Enter)).unwrap();
            assert_eq!(screen.selected_name().as_deref(), Some("B"));
            assert!(screen.group.is_empty() && !screen.changed_only);
            screen.key(key(KeyCode::Char('r'))).unwrap();
            screen.key(key(KeyCode::Esc)).unwrap();
            assert_eq!(screen.selected_name().as_deref(), Some("B"));
            screen.key(key(KeyCode::Esc)).unwrap();
            assert_eq!(screen.selected_name().as_deref(), Some("A"));
            assert_eq!(screen.group, previous_group);
            assert_eq!(screen.changed_only, changed);
        }
    }

    #[test]
    fn changed_keeps_hidden_requests_and_save_preserves_the_selected_setting() {
        let (mut screen, _requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":symbol("Other","y","y"),"B":symbol("Dependent","y","y")})),
        ));
        screen.draft.symbols.insert("B".into(), None);
        screen.key(key(KeyCode::Char('c'))).unwrap();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":symbol("Other","y","y"),"B":symbol("Dependent","n","n")})),
        ));
        assert_eq!(screen.names(), ["B"]);
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
        assert!(screen.history.is_empty());
        assert!(render(&mut screen, 80, 24).lines().any(|line|
            line.contains('*') && line.contains("Off") && line.contains("Unavailable")
        ));
        screen.pane = Pane::Review;
        let saved = screen.preview.take().unwrap();
        screen.accept(Resolved::Save {
            revision: 1,
            preview: saved,
            result: Ok(Arc::clone(&screen.session)),
            published: true,
        });
        assert!(!screen.changed_only);
        assert!(screen.draft.symbols.is_empty());
        assert!(!screen.message.contains("now unavailable"));
        screen.key(key(KeyCode::Esc)).unwrap();
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
        assert!(matches!(screen.pane, Pane::Detail));
    }

    #[test]
    fn completing_resolution_keeps_an_open_review_when_a_setting_becomes_hidden() {
        let (mut screen, _requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":symbol("Dependent","y","y"),"B":symbol("Parent","y","y")})),
        ));
        screen.edit("B".into(), false).unwrap();
        screen.key(key(KeyCode::Char('r'))).unwrap();
        screen.accept(Resolved::Preview(
            2,
            preview(json!({"A":symbol("Dependent","n","n"),"B":symbol("Parent","n","y")})),
        ));
        assert!(matches!(screen.pane, Pane::Review));
        assert_eq!(screen.selected_name().as_deref(), Some("A"));
        screen.key(key(KeyCode::Esc)).unwrap();
        assert!(matches!(screen.pane, Pane::Detail));
        assert_eq!(screen.selected_name().as_deref(), Some("A"));
    }

    #[test]
    fn changing_a_choice_in_changed_keeps_the_chosen_symbol_focused() {
        let (mut screen, requests, _temp) = screen();
        let symbols: serde_json::Map<String, Value> = ["A", "B", "C"]
            .into_iter()
            .map(|name| {
                let mut setting = symbol(name, if name == "C" { "y" } else { "n" }, "y");
                setting["choice"] =
                    json!({"name":"CHOICE", "selected":"C", "alternatives":["A","B","C"]});
                (name.to_owned(), setting)
            })
            .collect();
        screen.accept(Resolved::Preview(
            1,
            preview(Value::Object(symbols.clone())),
        ));
        screen.draft.symbols.insert("C".into(), Some("y".into()));
        screen.key(key(KeyCode::Char('c'))).unwrap();
        assert_eq!(screen.selected_name().as_deref(), Some("C"));
        screen.key(key(KeyCode::Char(' '))).unwrap();
        screen.key(key(KeyCode::Up)).unwrap(); // Select B.
        screen.key(key(KeyCode::Enter)).unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::Preview(2, _, false)));
        assert_eq!(screen.names(), ["A", "B", "C"]);
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
        screen.accept(Resolved::Preview(2, preview(Value::Object(symbols))));
        assert_eq!(screen.selected_name().as_deref(), Some("B"));
    }

    #[test]
    fn group_picker_keeps_deep_sibling_names_visible() {
        let (mut screen, _requests, _temp) = screen();
        let mut setting = symbol("Setting", "y", "y");
        let parent = "A long native parent menu whose name occupies most of the terminal width";
        setting["locations"] = json!([
            {"prompt":"Setting","menu":[parent,"Serial input"]},
            {"prompt":"Setting","menu":[parent,"Serial output"]}
        ]);
        screen.accept(Resolved::Preview(1, preview(json!({"A":setting}))));
        screen.key(key(KeyCode::Char('g'))).unwrap();
        for c in "serial".chars() {
            screen.key(key(KeyCode::Char(c))).unwrap();
        }
        let rendered = render(&mut screen, 80, 24);
        assert!(rendered.contains("Serial input"));
        assert!(rendered.contains("Serial output"));
        screen.key(key(KeyCode::Down)).unwrap();
        screen.key(key(KeyCode::Enter)).unwrap();
        assert_eq!(screen.group, [parent, "Serial output"]);
    }

    #[test]
    fn switching_profiles_keeps_the_draft_until_the_new_profile_resolves() {
        let (mut screen, requests, temp) = screen();
        screen.accept(Resolved::Preview(1, preview(json!({"OLD":symbol("Old", "n", "y")}))));
        screen.draft.symbols.insert("OLD".into(), Some("y".into()));
        screen.resolve().unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::Preview(2, _, false)));

        let choose = |screen: &mut Screen| {
            screen.key(key(KeyCode::F(3))).unwrap();
            let Work::FindProfiles(query) = requests.try_recv().unwrap() else {
                panic!("expected a profile query");
            };
            screen.accept(Resolved::Profiles(query - 1, Err("outdated result".into())));
            assert!(matches!(screen.editor, Some(Editor::FindProfiles(id)) if id == query));
            screen.accept(Resolved::Profiles(query, Ok(vec![
                ("other".into(), "second-board:nsh".into()),
            ])));
            assert!(render(screen, 90, 24).lines().any(|line|
                line.contains("fixture") && line.contains("sim:nsh") && line.contains("Current")
            ));
            for ch in "second-board".chars() {
                screen.key(key(KeyCode::Char(ch))).unwrap();
            }
            screen.key(key(KeyCode::Enter)).unwrap();
            assert!(matches!(&screen.editor, Some(Editor::ConfirmSwitch(name)) if name == "other"));
        };

        choose(&mut screen);
        screen.key(key(KeyCode::Esc)).unwrap();
        assert!(requests.try_recv().is_err());

        choose(&mut screen);
        screen.key(key(KeyCode::Char('y'))).unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::SwitchProfile(2, name) if name == "other"));
        let mut edited = preview(json!({"OLD":symbol("Old", "y", "y")}));
        edited.edits.insert(temp.0.join("fixture.conf"), "CONFIG_OLD=y".into());
        screen.accept(Resolved::Preview(2, edited));
        screen.accept(Resolved::Switched(2, Err("Profile is incompatible".into())));
        assert_eq!(screen.session.profile.name(), "fixture");
        assert_eq!(screen.draft.symbols["OLD"].as_deref(), Some("y"));
        assert!(render(&mut screen, 90, 24).contains("Profile is incompatible"));
        screen.key(key(KeyCode::Esc)).unwrap();

        choose(&mut screen);
        screen.key(key(KeyCode::Char('y'))).unwrap();
        assert!(matches!(requests.try_recv().unwrap(), Work::SwitchProfile(2, _)));
        let session = Session::new(
            temp.0.clone(),
            screen.session.app.clone(),
            Profile::from_data(json!({"name":"other","board":"second-board:nsh"}), vec![temp.0.join("profile.toml")]),
            temp.0.join("other-out"),
            Options::default(),
        ).unwrap();
        screen.accept(Resolved::Switched(
            2,
            Ok((Arc::new(session), preview(json!({"NEW":symbol("New", "y", "y")})))),
        ));
        assert_eq!(screen.session.profile.name(), "other");
        assert!(screen.draft.is_empty());
        assert_eq!(screen.baseline.as_deref(), Some(&json!({"symbols":{"NEW":{"effective":"y"}}})));
        assert!(!temp.0.join("fixture.conf").exists());
    }

    #[test]
    fn quitting_protects_source_changes_but_not_noops_or_published_sources() {
        let (mut screen, _requests, _temp) = screen();
        screen.accept(Resolved::Preview(
            1,
            preview(json!({"A":symbol("Setting","y","y")})),
        ));
        // An explicit source override can leave the native value unchanged.
        screen.draft.symbols.insert("A".into(), Some("y".into()));
        let path = screen.session.root.join("fixture.conf");
        screen
            .preview
            .as_mut()
            .unwrap()
            .edits
            .insert(path, "CONFIG_A=y\n".into());
        assert!(!screen.key(key(KeyCode::Char('q'))).unwrap());
        assert!(render(&mut screen, 80, 24).contains("Discard unsaved edits?"));
        assert!(screen.shortcuts().contains("Keep editing"));
        assert!(!screen.shortcuts().contains("q Quit"));
        assert!(!screen.key(key(KeyCode::Esc)).unwrap());
        assert!(screen.editor.is_none());
        screen
            .key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
            .unwrap();
        assert!(matches!(screen.editor, Some(Editor::Quit)));
        assert!(!screen.key(key(KeyCode::Enter)).unwrap()); // Safe default.
        screen.key(key(KeyCode::Char('q'))).unwrap();
        assert!(screen.key(key(KeyCode::Char('y'))).unwrap());
        screen.editor = None;
        screen.retry = true;
        assert!(screen.key(key(KeyCode::Char('q'))).unwrap());
        screen.retry = false;
        screen.preview.as_mut().unwrap().edits.clear();
        assert!(screen.key(key(KeyCode::Char('q'))).unwrap());
        screen.pending = true;
        assert!(!screen.key(key(KeyCode::Char('q'))).unwrap());
        assert!(matches!(screen.editor, Some(Editor::Quit)));
    }

    #[test]
    fn focus_is_visible_and_tab_does_not_open_review() {
        let (mut screen, _requests, _temp) = screen();
        let mut a = symbol("Readable setting", "y", "y");
        a["defaults"] = json!([{"value":"n","when":{"expression":"y","value":"y"}}]);
        screen.accept(Resolved::Preview(1, preview(json!({"A":a}))));
        for (width, height) in [(80, 24), (126, 34)] {
            screen.pane = Pane::List;
            assert!(render(&mut screen, width, height).contains("▶ Groups and settings"));
            screen.key(key(KeyCode::Tab)).unwrap();
            let detail = render(&mut screen, width, height);
            assert!(detail.contains("▶ Setting "));
            assert!(detail.contains("Current value: On (y)"));
            screen.key(key(KeyCode::Tab)).unwrap();
            assert!(matches!(screen.pane, Pane::List));
        }
        screen.key(key(KeyCode::Char('t'))).unwrap();
        assert!(screen.detail().contains("Default n when y"));
        screen.key(key(KeyCode::Char('t'))).unwrap();
        assert!(!screen.detail().contains("Default n when y"));
        assert!(screen.shortcuts().contains("Review"));
        assert!(!screen.shortcuts().contains("Save & sync"));
        screen.key(key(KeyCode::Char('S'))).unwrap();
        assert!(matches!(screen.pane, Pane::Review));
        assert!(screen.shortcuts().contains("Save & sync"));
        screen.key(key(KeyCode::Char('S'))).unwrap();
        assert!(screen.saving);
        assert!(!screen.shortcuts().contains("q Quit"));
        assert!(!screen.key(key(KeyCode::Char('q'))).unwrap());
        assert!(render(&mut screen, 80, 24).contains("Saving and preparing"));
    }

    #[test]
    fn review_shows_blockers_on_the_first_screen_and_keeps_the_final_change_reachable() {
        let (mut screen, _requests, _temp) = screen();
        let before: serde_json::Map<String, Value> = (0..40)
            .map(|n| (format!("SETTING_{n:02}"), symbol("Fixture", "n", "y")))
            .collect();
        screen.accept(Resolved::Preview(1, preview(Value::Object(before))));
        let after: serde_json::Map<String, Value> = (0..40)
            .map(|n| (format!("SETTING_{n:02}"), symbol("Fixture", "y", "y")))
            .collect();
        let mut changed = preview(Value::Object(after));
        changed.report["problems"] = json!(["Choose a supported native value before saving."]);
        changed
            .authored
            .push("example/native.conf\n  CONFIG_SETTING_00: n -> y".into());
        screen.accept(Resolved::Preview(1, changed));
        screen.pane = Pane::Review;
        for (width, height) in [(80, 24), (126, 34)] {
            screen.scroll = 0;
            let first = render(&mut screen, width, height);
            assert!(first.contains("40 native changes"));
            assert!(first.contains("Choose a supported native value"));
            screen.scroll = u16::MAX;
            assert!(render(&mut screen, width, height).contains("CONFIG_SETTING_39"));
        }
    }

    #[test]
    fn headless_selection_uses_the_supported_flag() {
        let error = select(
            "application",
            "--app",
            &["first".into(), "second".into()],
            false,
        )
        .unwrap_err();
        assert!(error.starts_with("select --app ("));
        assert!(!error.contains("--application"));
    }

    #[test]
    fn detail_explains_an_unavailable_setting_at_both_terminal_sizes() {
        let setting = json!({
            "type":"bool", "effective":"n", "visibility":"n",
            "locations":[{"prompt":"Fixture","help":"Long explanatory help comes after the blocker."}],
            "requires":{"expression":"CONFIG_A || CONFIG_B","value":"n"}
        });
        let detail = describe("FIXTURE", &setting);
        assert!(detail.find("Requires").unwrap() < detail.find("Long explanatory help").unwrap());
        let (mut screen, _requests, _temp) = screen();
        screen.accept(Resolved::Preview(1, preview(json!({"FIXTURE":setting}))));
        screen.filter = "CONFIG_FIXTURE".into();
        screen.pane = Pane::Detail;
        for (width, height) in [(80, 24), (126, 34)] {
            let rendered = render(&mut screen, width, height);
            assert!(rendered.contains("native requirements are not met"));
            assert!(rendered.contains("Requires CONFIG_A || CONFIG_B (n)"));
        }
    }
}
