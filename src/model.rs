use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use gpui::{ClipboardItem, Context, EventEmitter, SharedString, Task};
use pulse_core::{
    Change, FileSet, Location, Overview, Problem, Project, ProjectId, Question, Server, Servers,
    SessionId, Source, SourceId, Status, UNMAPPED, Workspace, set_label,
};
use pulse_design::{LevelSet, count};
use pulse_engine::{Command, Update};
use pulse_ssh::{Keyring, Remembering, SshClient};

use crate::{convert, link};

const HOLD: Duration = Duration::from_secs(3);
const SHOWN: Duration = Duration::from_secs(8);

pub fn servers() -> Arc<dyn Servers> {
    Arc::new(Remembering::new(
        SshClient::new(),
        Arc::new(Keyring::default()),
    ))
}

pub enum ModelEvent {
    Opening,
    Opened,
    Arrived(Rc<Update>),
    Copied { lines: usize, total: usize },
}

pub struct Listing {
    pub location: Location,
    pub folder: String,
    pub folders: Vec<String>,
    pub sets: Vec<FileSet>,
}

pub struct Model {
    commands: Sender<Command>,
    pub workspace: Arc<Workspace>,
    current: ProjectId,
    pub view: Option<Vec<SourceId>>,
    pub session: Option<SessionId>,
    opened: ProjectId,
    opening: u64,
    requests: u64,
    pub overview: Arc<Overview>,
    pub status: HashMap<SourceId, Status>,
    pub ready: bool,
    pub servers: Vec<Server>,
    pub browsing: Option<(Location, String)>,
    pub listing: Option<Listing>,
    came_from: Option<Listing>,
    pub problem: Option<Problem>,
    pub refused: Option<Problem>,
    pub held: HashSet<Location>,
    refusals: u64,
    wanted: Option<Location>,
    pub undo: Option<SharedString>,
    pub questions: Vec<(u64, Question)>,
    created: bool,
    restoring: Option<ProjectId>,
    quiet: Option<(ProjectId, Location, Vec<String>)>,
    _updates: Task<()>,
}

impl EventEmitter<ModelEvent> for Model {}

impl Model {
    pub fn new(
        commands: Sender<Command>,
        updates: Receiver<Update>,
        cx: &mut Context<Self>,
    ) -> Self {
        let task = cx.spawn(async move |this, cx| {
            while let Ok(first) = updates.recv().await {
                let applied = this.update(cx, |this, cx| {
                    this.apply(first, cx);
                    while let Ok(more) = updates.try_recv() {
                        this.apply(more, cx);
                    }
                });
                if applied.is_err() {
                    break;
                }
            }
        });
        cx.set_global(LevelSet::default());
        Self {
            commands,
            workspace: Arc::default(),
            current: UNMAPPED,
            view: None,
            session: None,
            opened: UNMAPPED,
            opening: 0,
            requests: 0,
            overview: Arc::default(),
            status: HashMap::new(),
            ready: false,
            servers: Vec::new(),
            browsing: None,
            listing: None,
            came_from: None,
            problem: None,
            refused: None,
            held: HashSet::new(),
            refusals: 0,
            wanted: None,
            undo: None,
            questions: Vec::new(),
            created: false,
            restoring: None,
            quiet: None,
            _updates: task,
        }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.try_send(command);
    }

    pub fn request(&mut self) -> u64 {
        self.requests += 1;
        self.requests
    }

    fn apply(&mut self, update: Update, cx: &mut Context<Self>) {
        let mine = |session: &SessionId| self.session == Some(*session);
        match update {
            Update::Workspace(workspace) => {
                self.workspace = workspace;
                if std::mem::take(&mut self.created)
                    && let Some(new) = self.workspace.projects.first()
                {
                    self.current = new.id;
                }
                if let Some(id) = self.restoring
                    && self.workspace.project(id).is_some()
                {
                    self.current = id;
                    self.restoring = None;
                }
                if self.restoring.is_none()
                    && self.workspace.project(self.current).is_none()
                    && let Some(first) = self.workspace.projects.first()
                {
                    self.current = first.id;
                }
                self.apply_levels(cx);
                link::keep(
                    &mut self.status,
                    &self.workspace.sources,
                    self.opened,
                    self.view.as_deref(),
                );
            }
            Update::Opened { request, session } => {
                if request == self.opening {
                    self.session = Some(session);
                    self.stop_following(session);
                    if let Some(location) = self.wanted.take() {
                        self.try_again(&location);
                    }
                    cx.emit(ModelEvent::Opened);
                } else {
                    self.send(Command::Close(session));
                }
            }
            Update::Overview { session, overview } if mine(&session) => {
                self.overview = overview.clone();
                cx.emit(ModelEvent::Arrived(Rc::new(Update::Overview {
                    session,
                    overview,
                })));
            }
            Update::Status {
                session,
                source,
                status,
            } if mine(&session) => {
                self.status.insert(source, status);
            }
            Update::Ready(session) if mine(&session) => {
                self.ready = true;
            }
            Update::ConnectFailed {
                session,
                source,
                problem,
            } if mine(&session) => {
                if let Some(log) = self.workspace.source(source) {
                    self.refuse(log.location.clone(), problem, cx);
                }
            }
            Update::Copied {
                session,
                text,
                lines,
                total,
            } => {
                if mine(&session) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    cx.emit(ModelEvent::Copied { lines, total });
                }
            }
            Update::Rows { session, .. }
            | Update::Earlier { session, .. }
            | Update::LoadingEarlier { session, .. }
            | Update::Hit { session, .. }
                if !mine(&session) => {}
            Update::Overview { .. }
            | Update::Status { .. }
            | Update::Ready(_)
            | Update::ConnectFailed { .. } => {}
            Update::Servers(servers) => self.servers = servers,
            Update::Folder {
                location,
                folder,
                folders,
                sets,
            } => {
                if self.browsing.as_ref() == Some(&(location.clone(), folder.clone())) {
                    self.listing = Some(Listing {
                        location,
                        folder,
                        folders,
                        sets,
                    });
                    self.browsing = None;
                    self.came_from = None;
                }
            }
            Update::Question { id, question } => self.questions.push((id, question)),
            Update::Withdrawn(id) => self.questions.retain(|(held, _)| *held != id),
            Update::Problem { session, problem } => {
                if session.is_none_or(|session| mine(&session)) {
                    if self.browsing.take().is_some() && self.came_from.is_some() {
                        self.listing = self.came_from.take();
                    }
                    self.problem = Some(problem);
                }
            }
            update => cx.emit(ModelEvent::Arrived(Rc::new(update))),
        }
        cx.notify();
    }

    fn refuse(&mut self, location: Location, problem: Problem, cx: &mut Context<Self>) {
        if !self.held.insert(location.clone()) {
            return;
        }
        self.refused = Some(problem);
        self.refusals += 1;
        let shown = self.refusals;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let held = this.update(cx, |this, cx| {
                this.held.remove(&location);
                cx.notify();
            });
            if held.is_ok() {
                cx.background_executor().timer(SHOWN - HOLD).await;
                let _ = this.update(cx, |this, cx| {
                    if this.refusals == shown {
                        this.dismiss_refusal(cx);
                    }
                });
            }
        })
        .detach();
    }

    pub fn dismiss_refusal(&mut self, cx: &mut Context<Self>) {
        self.refused = None;
        cx.notify();
    }

    pub fn connect_when_open(&mut self, location: Location) {
        self.wanted = Some(location);
    }

    fn try_again(&self, location: &Location) {
        let Some(session) = self.session else {
            return;
        };
        for source in self.workspace.sources_of(self.opened) {
            if source.location == *location {
                self.send(Command::TryNow {
                    session,
                    source: source.id,
                });
            }
        }
    }

    pub fn label(&self, source: &Source) -> String {
        label_among(&self.workspace.sources, source)
    }

    pub fn quiet(&mut self, project: ProjectId, location: Location, names: Vec<String>) {
        self.quiet = Some((project, location, names));
    }

    fn stop_following(&mut self, session: SessionId) {
        let Some((project, location, names)) = self.quiet.take() else {
            return;
        };
        for source in self.workspace.sources_of(project) {
            if source.location == location && names.contains(&source.name) {
                self.send(Command::Follow {
                    session,
                    source: source.id,
                    on: false,
                });
            }
        }
    }

    fn apply_levels(&self, cx: &mut Context<Self>) {
        let levels = self
            .project()
            .map_or_else(LevelSet::default, |p| convert::levels(&p.levels));
        if cx.try_global::<LevelSet>() != Some(&levels) {
            cx.set_global(levels);
        }
    }

    pub fn project(&self) -> Option<&Project> {
        self.workspace
            .project(self.current)
            .or_else(|| self.workspace.projects.first())
    }

    pub fn current(&self) -> ProjectId {
        self.project().map_or(UNMAPPED, |p| p.id)
    }

    pub fn current_name(&self) -> SharedString {
        self.project()
            .map_or_else(|| "No project".into(), |p| p.name.clone().into())
    }

    pub fn name_of(&self, project: ProjectId) -> SharedString {
        self.workspace
            .project(project)
            .map(|p| p.name.clone().into())
            .unwrap_or_default()
    }

    pub fn names(&self, except: Option<ProjectId>) -> Vec<SharedString> {
        self.workspace
            .projects
            .iter()
            .filter(|p| Some(p.id) != except)
            .map(|p| p.name.clone().into())
            .collect()
    }

    pub fn is_blank(&self) -> bool {
        self.workspace.sources.is_empty()
            && self.workspace.projects.iter().all(|p| p.id == UNMAPPED)
    }

    pub fn shown(&self) -> (Vec<&Source>, bool) {
        let whole: Vec<_> = self.workspace.sources_of(self.current()).collect();
        let Some(ids) = &self.view else {
            return (whole, false);
        };
        let shown: Vec<_> = self
            .workspace
            .sources
            .iter()
            .filter(|s| ids.contains(&s.id))
            .collect();
        let partial = whole.iter().any(|s| !ids.contains(&s.id));
        (shown, partial)
    }

    pub fn connect_server(&self, location: &Location, on: bool) -> bool {
        let Some(session) = self.session else {
            return false;
        };
        let known = link::known(&self.workspace.sources, &self.status, location);
        for (source, status) in &known {
            let source = *source;
            if !on {
                self.send(Command::Disconnect { session, source });
            } else if link::is_down(status) {
                self.send(Command::TryNow { session, source });
            }
        }
        !known.is_empty()
    }

    pub fn use_project(&mut self, id: ProjectId, cx: &mut Context<Self>) {
        self.current = id;
        self.apply_levels(cx);
        cx.notify();
    }

    pub fn open(
        &mut self,
        project: ProjectId,
        sources: Option<Vec<SourceId>>,
        cx: &mut Context<Self>,
    ) {
        self.close(cx);
        self.view = sources.clone();
        self.use_project(project, cx);
        self.opening += 1;
        self.opened = project;
        self.send(Command::Open {
            request: self.opening,
            project,
            sources,
            stream: true,
        });
        cx.emit(ModelEvent::Opening);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session.take() {
            self.send(Command::Close(session));
        }
        self.opening += 1;
        self.wanted = None;
        self.overview = Arc::default();
        self.status.clear();
        self.ready = false;
        cx.notify();
    }

    pub fn create_project(&mut self, name: SharedString, cx: &mut Context<Self>) {
        self.created = true;
        self.change(Change::CreateProject(name.into()), cx);
    }

    pub fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        let undo = match &change {
            Change::DeleteProject(id) => Some(format!("{} was deleted.", self.name_of(*id))),
            Change::MoveSource(id, to) => self
                .workspace
                .source(*id)
                .map(|s| format!("{} was moved to {}.", set_label(&s.name), self.name_of(*to))),
            Change::RemoveSource(id) => self.workspace.source(*id).map(|s| {
                format!(
                    "{} was removed from {}. Its files are untouched.",
                    set_label(&s.name),
                    self.name_of(s.project)
                )
            }),
            Change::RemoveLocation(project, location) => {
                let logs = self
                    .workspace
                    .sources_of(*project)
                    .filter(|log| log.location == *location)
                    .count();
                let name = match location {
                    Location::ThisComputer => "This computer",
                    Location::Server(name) | Location::Cloud(name) => name,
                };
                Some(format!(
                    "{name} and its {} were removed from {}. The files are untouched.",
                    count(logs, "log"),
                    self.name_of(*project)
                ))
            }
            Change::RenameProject(..) | Change::SetHistory(_) | Change::ForgetServer(_) => {
                self.send(Command::Change(change));
                cx.notify();
                return;
            }
            Change::ForgetBucket(_) => None,
            _ => None,
        };
        self.undo = undo.map(SharedString::from);
        self.send(Command::Change(change));
        cx.notify();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.undo = None;
        self.send(Command::Undo);
        cx.notify();
    }

    pub fn restore_current(&mut self, id: ProjectId) {
        self.current = id;
        self.restoring = Some(id);
    }

    pub fn dismiss_problem(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        cx.notify();
    }

    pub fn browse(&mut self, location: Location, folder: String, cx: &mut Context<Self>) {
        self.problem = None;
        self.listing = None;
        self.came_from = None;
        self.browsing = Some((location.clone(), folder.clone()));
        self.send(Command::Browse { location, folder });
        cx.notify();
    }

    pub fn step(&mut self, location: Location, folder: String, cx: &mut Context<Self>) {
        let held = self.listing.take().or_else(|| self.came_from.take());
        self.browse(location, folder, cx);
        self.came_from = held;
    }

    pub fn answer(&mut self, id: u64, answer: pulse_core::Answer, cx: &mut Context<Self>) {
        self.questions.retain(|(held, _)| *held != id);
        self.send(Command::Answer {
            question: id,
            answer,
        });
        cx.notify();
    }
}

fn label_among(sources: &[Source], source: &Source) -> String {
    let name = set_label(&source.name);
    let twins: Vec<&str> = sources
        .iter()
        .filter(|other| {
            other.id != source.id
                && other.project == source.project
                && other.location == source.location
                && other.name == source.name
        })
        .map(|other| other.folder.trim_end_matches('/'))
        .collect();
    let parts: Vec<&str> = source.folder.split('/').filter(|p| !p.is_empty()).collect();
    if twins.is_empty() || parts.is_empty() {
        return name.into();
    }
    let tail = (1..=parts.len())
        .map(|taken| parts[parts.len() - taken..].join("/"))
        .find(|tail| {
            let below = format!("/{tail}");
            !twins
                .iter()
                .any(|twin| *twin == tail || twin.ends_with(&below))
        })
        .unwrap_or_else(|| parts.join("/"));
    format!("{tail}/{name}")
}

#[cfg(test)]
mod tests {
    use pulse_core::{Load, SourceId};

    use super::*;

    #[test]
    fn logs_that_share_a_name_are_told_apart_by_folder() {
        let held = |id, folder: &str, name: &str| Source {
            id: SourceId(id),
            project: ProjectId(1),
            location: Location::Server("web".into()),
            folder: folder.into(),
            name: name.into(),
            format: None,
            filters: Vec::new(),
            load: Load::default(),
            follow: true,
            read_as: None,
            connected: None,
        };
        let sources = [
            held(1, "/srv/production/logs", "api.log"),
            held(2, "/srv/staging/logs", "api.log"),
            held(3, "/srv/staging/logs", "worker.log"),
            held(4, "/var/log", "syslog"),
            held(5, "/", "syslog"),
        ];
        let labels: Vec<_> = sources
            .iter()
            .map(|source| label_among(&sources, source))
            .collect();
        assert_eq!(
            labels,
            [
                "production/logs/api.log",
                "staging/logs/api.log",
                "worker.log",
                "log/syslog",
                "syslog",
            ]
        );
    }
}
