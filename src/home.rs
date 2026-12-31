use std::collections::HashSet;

use gpui::{
    ClipboardItem, Context, Entity, EventEmitter, FocusHandle, FontWeight, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use pulse_core::{Change, Location, Millis, ProjectId, Source, SourceId, Status, UNMAPPED};
use pulse_design::*;

use crate::{
    Go, Screen, link,
    model::Model,
    report,
    ui::{ago, long_path, page, refusal, short_path, sources_and_logs, stack, strip, theme_button},
};

struct Group<'a> {
    location: Location,
    name: SharedString,
    status: SharedString,
    link: LinkState,
    logs: Vec<(&'a Source, Option<&'a Status>)>,
}

pub struct Home {
    model: Entity<Model>,
    find: Entity<TextInput>,
    folded: HashSet<ProjectId>,
    folded_sources: HashSet<(ProjectId, Location)>,
    ticked: HashSet<SourceId>,
    creating: Option<Entity<ProjectForm>>,
    asking: Option<Entity<ConfirmDialog>>,
    reporting: Option<Entity<FeedbackDialog>>,
    draft: Feedback,
    sent: Option<SharedString>,
    undo: FocusHandle,
    moving: Option<SourceId>,
    _form: Option<Subscription>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Go> for Home {}

fn place_name(location: &Location) -> SharedString {
    match location {
        Location::ThisComputer => "This computer".into(),
        Location::Server(name) | Location::Cloud(name) => name.clone().into(),
    }
}

fn groups(model: &Model, project: ProjectId) -> Vec<Group<'_>> {
    let mut groups: Vec<(Location, Vec<_>)> = Vec::new();
    for log in model.workspace.sources_of(project) {
        let status = model.status.get(&log.id);
        match groups.iter_mut().find(|(place, _)| *place == log.location) {
            Some((_, logs)) => logs.push((log, status)),
            None => groups.push((log.location.clone(), vec![(log, status)])),
        }
    }
    groups
        .into_iter()
        .map(|(location, logs)| {
            let statuses: Vec<_> = match location {
                Location::ThisComputer => logs.iter().map(|(_, status)| *status).collect(),
                Location::Server(_) | Location::Cloud(_) => {
                    link::known(&model.workspace.sources, &model.status, &location)
                        .into_iter()
                        .map(|(_, status)| Some(status))
                        .collect()
                }
            };
            let connected = link::connected_at(&model.workspace.sources, &location);
            Group {
                name: place_name(&location),
                status: source_status(&location, &logs, &statuses, connected).into(),
                link: link::state(&location, &statuses),
                location,
                logs,
            }
        })
        .collect()
}

fn source_status(
    location: &Location,
    logs: &[(&Source, Option<&Status>)],
    statuses: &[Option<&Status>],
    connected: Option<Millis>,
) -> String {
    if *location == Location::ThisComputer {
        let folders: HashSet<_> = logs.iter().map(|(log, _)| &log.folder).collect();
        return match folders.iter().next() {
            Some(folder) if folders.len() == 1 => short_path(&long_path(folder)),
            _ => count(folders.len(), "folder"),
        };
    }
    link::describe(location, statuses).unwrap_or_else(|| match connected {
        Some(at) => format!("Last connected {}", ago(at)),
        None => "Not connected yet".into(),
    })
}

fn log_status(group: &Group, status: Option<&Status>) -> (SharedString, bool) {
    if group.link.is_down() {
        return ("Disconnected".into(), false);
    }
    let text = match status {
        Some(Status::Failed(problem)) => return (problem.what.clone().into(), true),
        Some(Status::Loading) => "Loading",
        Some(Status::Following) if matches!(group.location, Location::Server(_)) => "Streaming",
        Some(Status::Following) => "Following",
        Some(Status::Stopped) => "Not following",
        Some(Status::Disconnected | Status::Retrying { .. }) => "Disconnected",
        None if group.link == LinkState::Waiting => "Not connected",
        None => "Not open",
    };
    (text.into(), false)
}

fn about(model: &Model, source: &Source) -> String {
    let format = source
        .format
        .clone()
        .or_else(|| source.read_as.clone())
        .unwrap_or_else(|| "format found when opened".into());
    let files = model
        .overview
        .sources
        .iter()
        .find(|held| held.source == source.id)
        .map(|held| held.files.len())
        .filter(|files| *files > 0);
    match files {
        Some(files) => format!("{}, {format}", count(files, "file")),
        None => {
            let mut letters = format.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    }
}

impl Home {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hint = "Find a project, source or log";
        let find = cx.new(|cx| {
            TextInput::new(hint, window, cx)
                .icon(IconName::Search)
                .placeholder(hint)
        });
        let subscriptions = [
            cx.subscribe(&find, |_, _, _, cx| cx.notify()),
            cx.observe(&model, |_, _, cx| cx.notify()),
        ];
        Self {
            model,
            find,
            folded: HashSet::new(),
            folded_sources: HashSet::new(),
            ticked: HashSet::new(),
            creating: None,
            asking: None,
            reporting: None,
            draft: Feedback::default(),
            sent: None,
            undo: cx.focus_handle(),
            moving: None,
            _form: None,
            _subscriptions: subscriptions,
        }
    }

    fn close_forms(&mut self, cx: &mut Context<Self>) {
        self.creating = None;
        self.asking = None;
        self.reporting = None;
        self.moving = None;
        self._form = None;
        cx.notify();
    }

    fn start_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_forms(cx);
        let names = self.model.read(cx).names(None);
        let form = cx.new(|cx| ProjectForm::new(names, window, cx));
        self._form = Some(
            cx.subscribe_in(&form, window, |this, _, event, window, cx| {
                if let ProjectFormEvent::Submitted(name) = event {
                    this.model
                        .update(cx, |model, cx| model.create_project(name.clone(), cx));
                    this.find.update(cx, |find, cx| find.set_text("", cx));
                }
                this.close_forms(cx);
                window.blur(cx);
            }),
        );
        self.creating = Some(form);
    }

    fn ask_to_remove(&mut self, id: SourceId, window: &mut Window, cx: &mut Context<Self>) {
        self.close_forms(cx);
        let model = self.model.read(cx);
        let Some(source) = model.workspace.source(id) else {
            return;
        };
        let name = model.label(source);
        let place = place_name(&source.location);
        let project = model.name_of(source.project);
        let dialog = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Remove {name} from {project}?"),
                format!("This removes the log on {place} and its filters from the project. Its files are not deleted."),
                "Remove log",
                window,
                cx,
            )
        });
        self._form = Some(
            cx.subscribe_in(&dialog, window, move |this, _, event, window, cx| {
                if *event == ConfirmDialogEvent::Confirmed {
                    this.model
                        .update(cx, |model, cx| model.change(Change::RemoveSource(id), cx));
                    window.focus(&this.undo, cx);
                }
                this.close_forms(cx);
            }),
        );
        self.asking = Some(dialog);
    }

    fn ask_to_remove_source(
        &mut self,
        project: ProjectId,
        location: Location,
        logs: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_forms(cx);
        let (name, logs) = (place_name(&location), count(logs, "log"));
        let from = self.model.read(cx).name_of(project);
        let dialog = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Remove {name} from {from}?"),
                format!("This removes the source, its {logs} and their filters from the project. The files on {name} are not deleted."),
                format!("Remove source and {logs}"),
                window,
                cx,
            )
        });
        self._form = Some(
            cx.subscribe_in(&dialog, window, move |this, _, event, window, cx| {
                if *event == ConfirmDialogEvent::Confirmed {
                    let change = Change::RemoveLocation(project, location.clone());
                    this.model.update(cx, |model, cx| model.change(change, cx));
                    window.focus(&this.undo, cx);
                }
                this.close_forms(cx);
            }),
        );
        self.asking = Some(dialog);
    }

    fn start_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_forms(cx);
        let draft = self.draft.clone();
        let dialog = cx.new(|cx| FeedbackDialog::new(report::REPOSITORY, draft, window, cx));
        self._form = Some(cx.subscribe(&dialog, |this, _, event, cx| {
            match event {
                FeedbackDialogEvent::Submitted(feedback) => this.send_report(feedback, cx),
                FeedbackDialogEvent::Cancelled(draft) => this.draft = draft.clone(),
            }
            this.close_forms(cx);
        }));
        self.reporting = Some(dialog);
    }

    fn send_report(&mut self, feedback: &Feedback, cx: &mut Context<Self>) {
        let issue = report::issue(feedback, &report::system());
        let copied = issue.copy.is_some();
        if let Some(text) = issue.copy {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        cx.open_url(&issue.link);
        let paste = if copied {
            " Your description is on the clipboard, ready to paste."
        } else {
            ""
        };
        self.sent = Some(
            format!(
                "{} “{}” is open in your browser. Create the issue on GitHub to send it.{paste}",
                feedback.kind.name(),
                feedback.title
            )
            .into(),
        );
        self.draft = Feedback {
            kind: feedback.kind,
            include_details: feedback.include_details,
            ..Feedback::default()
        };
    }

    fn open(&mut self, project: ProjectId, sources: Option<Vec<SourceId>>, cx: &mut Context<Self>) {
        self.model
            .update(cx, |model, cx| model.open(project, sources, cx));
        cx.emit(Go(Screen::Viewer));
    }

    fn on_project(&mut self, project: ProjectId, event: ProjectEvent, cx: &mut Context<Self>) {
        match event {
            ProjectEvent::Fold { open: true } => _ = self.folded.remove(&project),
            ProjectEvent::Fold { open: false } => _ = self.folded.insert(project),
            ProjectEvent::Open => self.open(project, None, cx),
            ProjectEvent::Settings => {
                self.model
                    .update(cx, |model, cx| model.use_project(project, cx));
                cx.emit(Go(Screen::Settings));
            }
        }
        cx.notify();
    }

    fn tick(&mut self, project: ProjectId, logs: &[SourceId], cx: &Context<Self>) {
        let workspace = &self.model.read(cx).workspace;
        self.ticked.retain(|held| {
            workspace
                .source(*held)
                .is_some_and(|log| log.project == project)
        });
        self.ticked.extend(logs);
    }

    fn on_source(
        &mut self,
        project: ProjectId,
        location: &Location,
        event: SourceEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = self.model.read(cx);
        let logs: Vec<SourceId> = model
            .workspace
            .sources_of(project)
            .filter(|log| log.location == *location)
            .map(|log| log.id)
            .collect();
        match event {
            SourceEvent::Fold { open } => {
                let source = (project, location.clone());
                if open {
                    self.folded_sources.remove(&source);
                } else {
                    self.folded_sources.insert(source);
                }
            }
            SourceEvent::Remove => {
                self.ask_to_remove_source(project, location.clone(), logs.len(), window, cx)
            }
            SourceEvent::Select(true) => self.tick(project, &logs, cx),
            SourceEvent::Select(false) => self.ticked.retain(|id| !logs.contains(id)),
            SourceEvent::Connect(on) => {
                if !model.connect_server(location, on) {
                    self.open(project, Some(logs), cx);
                    if on {
                        self.model
                            .update(cx, |model, _| model.connect_when_open(location.clone()));
                    }
                }
            }
        }
        cx.notify();
    }

    fn on_log(
        &mut self,
        id: SourceId,
        event: &LogEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = self.model.read(cx);
        let Some(source) = model.workspace.source(id) else {
            return;
        };
        let project = source.project;
        let targets: Vec<_> = model
            .workspace
            .projects
            .iter()
            .filter(|p| p.id != project)
            .map(|p| p.id)
            .collect();
        match event {
            LogEvent::Select(true) => self.tick(project, &[id], cx),
            LogEvent::Select(false) => _ = self.ticked.remove(&id),
            LogEvent::Open => self.open(project, Some(vec![id]), cx),
            LogEvent::Move => {
                let moving = (self.moving != Some(id)).then_some(id);
                self.close_forms(cx);
                self.moving = moving;
            }
            LogEvent::MoveTo(ix) => {
                if let Some(target) = targets.get(*ix).copied() {
                    self.model.update(cx, |model, cx| {
                        model.change(Change::MoveSource(id, target), cx)
                    });
                }
                self.close_forms(cx);
            }
            LogEvent::Remove => self.ask_to_remove(id, window, cx),
        }
        cx.notify();
    }
}

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let model = self.model.read(cx);
        let workspace = model.workspace.clone();
        let find = self.find.read(cx).text().trim().to_lowercase();
        let any = !model.is_blank();
        let summary = format!(
            "{}, {}",
            count(workspace.projects.len(), "project"),
            sources_and_logs(workspace.sources.iter())
        );
        self.ticked.retain(|id| workspace.source(*id).is_some());
        let down: HashSet<SourceId> = workspace
            .projects
            .iter()
            .flat_map(|project| groups(model, project.id))
            .filter(|group| group.link.is_down())
            .flat_map(|group| group.logs)
            .map(|(log, _)| log.id)
            .collect();
        let picked: Vec<SourceId> = workspace
            .sources
            .iter()
            .filter(|s| self.ticked.contains(&s.id) && !down.contains(&s.id))
            .map(|s| s.id)
            .collect();
        let picked_project = picked
            .first()
            .and_then(|id| workspace.source(*id))
            .map(|s| s.project);

        let mut listed = Vec::new();
        for project in workspace.projects.iter().filter(|_| any) {
            let matches = |text: &str| find.is_empty() || text.to_lowercase().contains(&find);
            let groups = groups(model, project.id);
            let seen: HashSet<SourceId> = groups
                .iter()
                .flat_map(|group| group.logs.iter().map(move |(log, _)| (group, log)))
                .filter(|(group, log)| {
                    matches(&format!("{} {} {}", log.name, group.name, project.name))
                })
                .map(|(_, log)| log.id)
                .collect();
            if !matches(&project.name) && seen.is_empty() {
                continue;
            }
            listed.push((project, groups, seen));
        }
        let undo = model.undo.clone();
        let problem = model.problem.clone();

        let mut sections = Vec::new();
        for (project, groups, seen) in listed {
            let id = project.id;
            let open = !find.is_empty() || !self.folded.contains(&id);
            let total: usize = groups.iter().map(|group| group.logs.len()).sum();
            let status = if total == 0 {
                "Empty".to_string()
            } else {
                sources_and_logs(workspace.sources_of(id))
            };
            let lost = groups.iter().filter(|group| group.link.is_down()).count();
            let trouble =
                (lost > 0).then(|| format!("{} disconnected", count(lost, "source")).into());
            let targets: Vec<SharedString> = model.names(Some(id));
            sections.push(
                stack(0.)
                    .child(
                        ProjectHeading::new(format!("project-{}", id.0), project.name.clone(), status)
                            .trouble(trouble)
                            .open(open)
                            .settings(id != UNMAPPED)
                            .can_open(total > 0)
                            .on_event(cx.listener(move |this, event: &ProjectEvent, _, cx| {
                                this.on_project(id, *event, cx)
                            })),
                    )
                    .when(open && total == 0, |this| {
                        this.child(
                            div()
                                .py(px(14.))
                                .pl(px(12.))
                                .text_color(t.muted)
                                .child(if id == UNMAPPED {
                                    "No sources here. When you delete a project, its sources move here."
                                } else {
                                    "No sources yet. Use Add source at the top, or move a log here from another project."
                                }),
                        )
                    })
                    .when(open, |this| {
                        this.children(groups.into_iter().enumerate().filter_map(|(at, group)| {
                            let logs: Vec<_> =
                                group.logs.iter().filter(|(log, _)| seen.contains(&log.id)).collect();
                            let shown = logs.len();
                            if shown == 0 {
                                return None;
                            }
                            let ticked =
                                group.logs.iter().filter(|(log, _)| self.ticked.contains(&log.id));
                            let location = group.location.clone();
                            let unfolded = !find.is_empty()
                                || !self.folded_sources.contains(&(id, location.clone()));
                            let logs = if unfolded { logs } else { Vec::new() };
                            let heading = SourceHeading::new(
                                format!("source-{}-{at}", id.0),
                                group.name.clone(),
                                group.status.clone(),
                                group.link,
                            )
                            .open(unfolded)
                            .logs(group.logs.len())
                            .remote(group.location != Location::ThisComputer)
                            .cloud(matches!(group.location, Location::Cloud(_)))
                            .held(model.held.contains(&group.location))
                            .selected(Check::of(ticked.count(), group.logs.len()))
                            .on_event(cx.listener(move |this, event: &SourceEvent, window, cx| {
                                this.on_source(id, &location, *event, window, cx)
                            }));
                            let above = if at == 0 { 12. } else { 14. };
                            Some(stack(0.).pt(px(above)).child(heading).children(
                                logs.into_iter().enumerate().map(|(ix, (log, status))| {
                                    let log_id = log.id;
                                    let (status, trouble) = log_status(&group, *status);
                                    LogEntry::new(
                                        format!("log-{}", log_id.0),
                                        model.label(log),
                                        about(model, log),
                                    )
                                    .source(group.name.clone(), group.link)
                                    .status(status)
                                    .trouble(trouble)
                                    .last(ix + 1 == shown)
                                    .selected(self.ticked.contains(&log_id))
                                    .can_move(!targets.is_empty())
                                    .when(self.moving == Some(log_id), |this| {
                                        this.moving(targets.clone())
                                    })
                                    .filters(log.filters.iter().cloned().map(SharedString::from))
                                    .on_event(cx.listener(
                                        move |this, event: &LogEvent, window, cx| {
                                            this.on_log(log_id, event, window, cx)
                                        },
                                    ))
                                }),
                            ))
                        }))
                    }),
            );
        }
        let none = any && sections.is_empty();
        let go =
            |screen: Screen| cx.listener(move |_, _: &gpui::ClickEvent, _, cx| cx.emit(Go(screen)));

        page(cx)
            .child(
                Header::new("PulseReader")
                    .leading(Logo::new())
                    .child(
                        div().font_weight(FontWeight::MEDIUM).child(
                            Button::new("help", "Help and feedback")
                                .quiet()
                                .icon(IconName::Help)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.start_report(window, cx)
                                })),
                        ),
                    )
                    .child(theme_button(cx))
                    .when(any, |this| {
                        this.child(
                            Button::new("add", "Add source")
                                .icon(IconName::Plus)
                                .primary()
                                .on_click(go(Screen::Connect)),
                        )
                    }),
            )
            .child(
                div()
                    .id("page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        stack(26.)
                            .w_full()
                            .max_w(px(1280.))
                            .px(px(48.))
                            .py(px(32.))
                            .when_some(problem, |this, problem| {
                                this.child(strip(
                                    format!("{} {}", problem.what, problem.next),
                                    cx,
                                    Button::new("understood", "Dismiss").link().on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.model
                                                .update(cx, |model, cx| model.dismiss_problem(cx))
                                        }),
                                    ),
                                ))
                            })
                            .when(any, |this| {
                                this.child(
                                    div()
                                        .flex()
                                        .items_end()
                                        .gap(px(14.))
                                        .child(div().flex_1().child(
                                            PageTitle::new("Your sources").about(summary),
                                        ))
                                        .child(div().w(px(280.)).child(self.find.clone()))
                                        .child(
                                            Button::new("new", "New project")
                                                .icon(IconName::Plus)
                                                .size(ButtonSize::Medium)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.start_new(window, cx)
                                                })),
                                        )
                                        .child(match picked_project {
                                            None => div()
                                                .py(px(8.))
                                                .text_color(t.muted)
                                                .child("Tick logs to open them together")
                                                .into_any_element(),
                                            Some(project) => {
                                                let label = if picked.len() == 1 {
                                                    "Open 1 log".to_string()
                                                } else {
                                                    format!("Open {} logs together", picked.len())
                                                };
                                                Button::new("open", label)
                                                    .primary()
                                                    .size(ButtonSize::Medium)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.open(project, Some(picked.clone()), cx)
                                                    }))
                                                    .into_any_element()
                                            }
                                        }),
                                )
                            })
                            .children(self.creating.clone())
                            .when_some(undo, |this, text| {
                                this.child(strip(
                                    text,
                                    cx,
                                    Button::new("undo", "Undo")
                                        .link()
                                        .focus_handle(&self.undo)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.model.update(cx, |model, cx| model.undo(cx))
                                        })),
                                ))
                            })
                            .when_some(self.sent.clone(), |this, text| {
                                this.child(strip(
                                    text,
                                    cx,
                                    Button::new("dismiss-sent", "Dismiss").link().on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.sent = None;
                                            cx.notify();
                                        }),
                                    ),
                                ))
                            })
                            .when(!sections.is_empty(), |this| {
                                this.child(stack(34.).children(sections))
                            })
                            .when(none, |this| {
                                this.child(format!(
                                    "No project, source or log has “{}” in its name.",
                                    self.find.read(cx).text()
                                ))
                            })
                            .when(!any && self.creating.is_none(), |this| {
                                this.child(PageTitle::new("Create a project to start").about(
                                    "A project keeps related logs together, with its own formats and levels. Add files from this computer, a server or cloud storage to it.",
                                ))
                                .child(
                                    div().flex().child(
                                        Button::new("first", "New project")
                                            .icon(IconName::Plus)
                                            .primary()
                                            .size(ButtonSize::Medium)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_new(window, cx)
                                            })),
                                    ),
                                )
                            }),
                    ),
            )
            .children(refusal(&self.model, cx))
            .children(self.asking.clone())
            .children(self.reporting.clone())
    }
}
