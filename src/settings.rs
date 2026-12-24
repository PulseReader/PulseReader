use std::{collections::HashMap, time::Duration};

use gpui::{
    Context, Entity, EventEmitter, FontWeight, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use pulse_core::{CUSTOM_PATTERN, Change, FieldKey, ProjectId, Sample, UNMAPPED};
use pulse_design::*;
use pulse_engine::{Command, Update};

use crate::{
    Go, Screen, convert,
    model::{Model, ModelEvent},
    ui::{page, stack},
};

struct Format {
    name: &'static str,
    about: &'static str,
    sample: &'static str,
}

const CUSTOM: usize = 6;

const FORMATS: [Format; 7] = [
    Format {
        name: "JSON lines",
        about: "One JSON object per line. Nested objects open up in the detail panel.",
        sample: r#"{"ts":"2026-12-22T14:10:42Z","level":40,"msg":"payment gateway timed out","order":"88450","ms":30000}"#,
    },
    Format {
        name: "Logfmt",
        about: "Pairs of key=value, with quotes around values that contain spaces.",
        sample: r#"ts=2026-12-22T14:10:44Z level=warn msg="retry scheduled" job=capture-612 attempt=2 wait=15s"#,
    },
    Format {
        name: "Syslog, RFC 5424",
        about: "The newer syslog format, with a full date, time zone and structured data.",
        sample: "<165>1 2026-12-22T14:10:45.003Z prod-web-02 sshd 2211 ID47 - Accepted publickey for deploy from 10.0.4.17",
    },
    Format {
        name: "Syslog, RFC 3164",
        about: "The classic syslog format. It has no year, so the year comes from the file’s modified date.",
        sample: "Dec 22 14:10:45 prod-web-02 sshd[2211]: Accepted publickey for deploy from 10.0.4.17",
    },
    Format {
        name: "Access logs",
        about: "Apache and nginx access logs, in the common and combined formats. Server errors show as Error and client errors as Warn.",
        sample: r#"10.0.4.17 - - [22/Dec/2026:14:10:46 +0000] "POST /checkout HTTP/1.1" 504 182 "-" "curl/8.5.0""#,
    },
    Format {
        name: "Console logs",
        about: "What an app prints to the terminal: a time, a level and a message. A thread or logger name in brackets before the level becomes its own field.",
        sample: "2026-12-22 14:10:46.502 [main] INFO Server listening on port 8080",
    },
    Format {
        name: CUSTOM_PATTERN,
        about: "Describe your own format once, then use it for any log.",
        sample: "2026-12-22 14:10:47,118 [worker-3] WARN queue depth above limit",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Details,
    Format,
    Levels,
}

struct Gone {
    id: ProjectId,
    name: SharedString,
    sources: usize,
}

#[derive(Clone, PartialEq)]
struct Asked {
    project: ProjectId,
    pattern: String,
    roles: Vec<(String, String, pulse_core::FieldRole)>,
    line: String,
}

pub struct Settings {
    model: Entity<Model>,
    section: Section,
    details: Entity<ProjectDetails>,
    gone: Option<Gone>,
    editor: Entity<LevelEditor>,
    project: Option<ProjectId>,
    selected: usize,
    sample: Entity<TextInput>,
    pattern: Entity<TextInput>,
    asked: Option<Asked>,
    waiting: HashMap<u64, (usize, String)>,
    results: HashMap<usize, (String, Sample)>,
    copying: Vec<ProjectId>,
    restored: Option<SharedString>,
    typing: Option<Task<()>>,
    _subscriptions: [Subscription; 7],
}

impl EventEmitter<Go> for Settings {}

fn info(model: &Model) -> ProjectInfo {
    let id = model.current();
    ProjectInfo {
        name: model.current_name(),
        others: model.names(Some(id)),
        sources: model.workspace.sources_of(id).count(),
        home: (id != UNMAPPED).then(|| model.name_of(UNMAPPED)),
    }
}

impl Settings {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sample = cx.new(|cx| {
            TextInput::new("Try a line", window, cx)
                .rows(2)
                .mono()
                .with_text(FORMATS[0].sample)
        });
        let pattern = cx.new(|cx| TextInput::new("Pattern", window, cx).rows(2).mono());
        let editor = cx.new(|cx| LevelEditor::new(window, cx));
        let info = info(model.read(cx));
        let details = cx.new(|cx| ProjectDetails::new(info, window, cx));
        let subscriptions = [
            cx.subscribe(&details, |this, _, event, cx| this.on_details(event, cx)),
            cx.subscribe(&sample, |this, _, event, cx| {
                if *event == TextInputEvent::Changed {
                    this.try_line(cx);
                }
                cx.notify();
            }),
            cx.subscribe(&pattern, |this, _, event, cx| {
                if *event == TextInputEvent::Changed {
                    this.save_pattern_soon(cx);
                }
            }),
            cx.observe_in(&model, window, |this, _, window, cx| {
                this.follow_project(window, cx);
                this.try_line(cx);
                cx.notify();
            }),
            cx.subscribe(&model, |this, _, event, cx| {
                if let ModelEvent::Arrived(update) = event
                    && let Update::Sample { request, sample } = update.as_ref()
                    && let Some((ix, line)) = this.waiting.remove(request)
                {
                    this.results.insert(ix, (line, sample.clone()));
                    cx.notify();
                }
            }),
            cx.observe(&editor, |_, _, cx| cx.notify()),
            cx.subscribe(&editor, |this, _, LevelEditorEvent::Saved(levels), cx| {
                let levels = convert::levels_back(levels);
                this.model.update(cx, |model, cx| {
                    let project = model.current();
                    model.change(Change::SetLevels(project, levels), cx);
                });
            }),
        ];
        Self {
            model,
            section: Section::Format,
            details,
            gone: None,
            editor,
            project: None,
            selected: 0,
            sample,
            pattern,
            asked: None,
            waiting: HashMap::new(),
            results: HashMap::new(),
            copying: Vec::new(),
            restored: None,
            typing: None,
            _subscriptions: subscriptions,
        }
    }

    fn follow_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let Some((id, name, pattern)) = model
            .project()
            .map(|p| (p.id, SharedString::from(p.name.clone()), p.pattern.clone()))
        else {
            return;
        };
        let info = info(model);
        let copy = (!self.copying.is_empty())
            .then(|| {
                model
                    .workspace
                    .projects
                    .iter()
                    .find(|p| !self.copying.contains(&p.id))
                    .map(|p| p.name.clone())
            })
            .flatten();
        let back = self.restored.clone().filter(|name| {
            model
                .workspace
                .projects
                .iter()
                .any(|p| p.name == name.as_ref())
        });
        let same = self.project == Some(id);
        self.details.update(cx, |details, cx| {
            if same {
                details.set_info(info, cx)
            } else {
                details.set_project(info, cx)
            }
            if let Some(copy) = &copy {
                details.say(format!("{copy} was added to Your sources."), cx);
            }
            if let Some(back) = &back {
                details.say(format!("{back} is back."), cx);
            }
        });
        if copy.is_some() {
            self.copying.clear();
        }
        if back.is_some() {
            self.restored = None;
        }
        if !same {
            self.project = Some(id);
            self.editor
                .update(cx, |editor, cx| editor.set_project(name, window, cx));
            self.pattern
                .update(cx, |input, cx| input.set_text(pattern, cx));
            self.typing = None;
        } else {
            self.editor
                .update(cx, |editor, _| editor.set_project_name(name));
        }
    }

    fn try_line(&mut self, cx: &mut Context<Self>) {
        let line = self.sample.read(cx).text().trim().to_string();
        let model = self.model.read(cx);
        let Some(project) = model.project() else {
            return;
        };
        let mut roles: Vec<_> = project
            .roles
            .iter()
            .map(|(key, role)| (key.format.clone(), key.field.clone(), *role))
            .collect();
        roles.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        let asked = Asked {
            project: project.id,
            pattern: project.pattern.clone(),
            roles,
            line: line.clone(),
        };
        if self.asked.as_ref() == Some(&asked) {
            return;
        }
        let id = project.id;
        self.asked = Some(asked);
        self.waiting.clear();
        if line.is_empty() {
            self.results.clear();
            return;
        }
        for (ix, format) in FORMATS.iter().enumerate() {
            let request = self.model.update(cx, |model, _| model.request());
            self.waiting.insert(request, (ix, line.clone()));
            self.model.read(cx).send(Command::TryLine {
                request,
                project: id,
                format: format.name.into(),
                line: line.clone(),
            });
        }
    }

    fn save_pattern_soon(&mut self, cx: &mut Context<Self>) {
        self.typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            this.update(cx, |this, cx| this.save_pattern(cx)).ok();
        }));
    }

    fn save_pattern(&mut self, cx: &mut Context<Self>) {
        self.typing = None;
        let Some(id) = self.project else { return };
        let text = self.pattern.read(cx).text().to_string();
        let changed = self
            .model
            .read(cx)
            .workspace
            .project(id)
            .is_some_and(|project| project.pattern != text);
        if changed {
            self.model.update(cx, |model, cx| {
                model.change(Change::SetPattern(id, text), cx)
            });
        }
    }

    fn on_details(&mut self, event: &ProjectDetailsEvent, cx: &mut Context<Self>) {
        let Some(id) = self.project else { return };
        match event {
            ProjectDetailsEvent::Renamed(name) => {
                let name = name.to_string();
                self.model.update(cx, |model, cx| {
                    model.change(Change::RenameProject(id, name), cx)
                });
            }
            ProjectDetailsEvent::Duplicate => {
                self.copying = self
                    .model
                    .read(cx)
                    .workspace
                    .projects
                    .iter()
                    .map(|p| p.id)
                    .collect();
                self.model.update(cx, |model, cx| {
                    model.change(Change::DuplicateProject(id), cx)
                });
            }
            ProjectDetailsEvent::Delete => {
                let model = self.model.read(cx);
                let sources = model.workspace.sources_of(id).count();
                let name = model.name_of(id);
                self.gone = Some(Gone { id, name, sources });
                self.model
                    .update(cx, |model, cx| model.change(Change::DeleteProject(id), cx));
            }
        }
        cx.notify();
    }

    fn undo_delete(&mut self, cx: &mut Context<Self>) {
        let Some(gone) = self.gone.take() else { return };
        self.section = Section::Details;
        self.restored = Some(gone.name);
        self.model.update(cx, |model, cx| {
            model.undo(cx);
            model.restore_current(gone.id);
        });
        self.project = None;
        cx.notify();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_pattern(cx);
        let saved = self.editor.update(cx, |editor, cx| {
            !editor.is_unsaved() || editor.save(window, cx)
        });
        if saved {
            let model = self.model.read(cx);
            let viewing = model.session.is_some()
                && model
                    .shown()
                    .0
                    .iter()
                    .all(|source| source.project == model.current());
            cx.emit(Go(if viewing {
                Screen::Viewer
            } else {
                Screen::Home
            }));
        } else {
            self.section = Section::Levels;
            cx.notify();
        }
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        self.save_pattern(cx);
        if self.gone.take().is_some() {
            self.section = Section::Format;
            self.project = None;
        }
        cx.emit(Go(Screen::Home));
    }

    fn render_gone(&self, gone: &Gone, cx: &mut Context<Self>) -> gpui::Div {
        let home = self.model.read(cx).name_of(UNMAPPED);
        let note = match gone.sources {
            0 => "It had no logs to move.".to_string(),
            1 => format!(
                "Its log is now in {home}, with the same filters. The log files are untouched."
            ),
            n => format!(
                "Its {n} logs are now in {home}, with the same filters. The log files are untouched."
            ),
        };
        stack(12.)
            .child(PageTitle::new(format!("{} was deleted", gone.name)).about(note))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        Button::new("sources", "Go to all sources")
                            .primary()
                            .size(ButtonSize::Medium)
                            .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
                    )
                    .child(
                        Button::new("undo", "Undo")
                            .size(ButtonSize::Medium)
                            .on_click(cx.listener(|this, _, _, cx| this.undo_delete(cx))),
                    ),
            )
    }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.selected != ix {
            self.selected = ix;
            self.sample
                .update(cx, |input, cx| input.set_text(FORMATS[ix].sample, cx));
            self.try_line(cx);
        }
        self.section = Section::Format;
        cx.notify();
    }

    fn format_page(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = cx.theme().clone();
        let selected = self.selected;
        let format = &FORMATS[selected];
        let line: SharedString = self.sample.read(cx).text().trim().to_string().into();
        let result = |ix: usize| {
            self.results
                .get(&ix)
                .filter(|(tried, _)| tried == line.as_ref())
                .map(|(_, sample)| sample)
        };
        let (status, bad) = match result(selected) {
            _ if line.is_empty() => ("Paste a line from your log to test it".to_string(), false),
            Some(Sample::Fits(parsed)) => (
                format!(
                    "This line fits, with {}",
                    count(parsed.fields.len(), "field")
                ),
                false,
            ),
            Some(Sample::DoesNotFit) => (format!("This line doesn’t fit {}", format.name), true),
            Some(Sample::BrokenPattern(_)) => (
                "The pattern has a mistake in it. Check for unclosed brackets.".to_string(),
                true,
            ),
            None => (String::new(), false),
        };
        let other = bad
            .then(|| {
                (0..FORMATS.len()).find(|ix| {
                    *ix != CUSTOM && *ix != selected && matches!(result(*ix), Some(Sample::Fits(_)))
                })
            })
            .flatten();
        let fields: Option<Vec<ParsedField>> = match result(selected) {
            Some(Sample::Fits(parsed)) => Some(
                parsed
                    .fields
                    .iter()
                    .map(|field| ParsedField {
                        name: field.name.clone().into(),
                        value: field.value.clone().into(),
                        range: field.range.clone(),
                        role: convert::role(field.role),
                    })
                    .collect(),
            ),
            _ => None,
        };
        stack(24.)
            .max_w(px(904.))
            .child(PageTitle::new(format.name).about(format.about))
            .when(selected == CUSTOM, |this| {
                this.child(
                    Field::new("Pattern", self.pattern.clone())
                        .note("A regular expression. Each named group becomes a field."),
                )
            })
            .child(Field::new("Try a line", self.sample.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if bad { t.error } else { t.ink })
                            .child(status),
                    )
                    .when_some(other, |this, ix| {
                        this.child(
                            Button::new("instead", format!("Use {} instead", FORMATS[ix].name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected = ix;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when_some(fields, |this, fields| {
                let names: Vec<String> = fields.iter().map(|f| f.name.to_string()).collect();
                let model = self.model.clone();
                let id = self.project;
                this.child(FormatSample::new(line.clone(), fields.clone()))
                    .child(FieldTable::new(fields).on_change(move |ix, role, _, cx| {
                        let Some(id) = id else { return };
                        let key = FieldKey {
                            format: FORMATS[selected].name.into(),
                            field: names[ix].clone(),
                        };
                        model.update(cx, |model, cx| {
                            model.change(Change::SetRole(id, key, convert::role_back(role)), cx)
                        });
                    }))
            })
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let selected = self.selected;
        let section = self.section;
        let gone = self.gone.is_some();
        let editor = self.editor.read(cx);
        let levels_note = if editor.is_unsaved() {
            "Changes not saved yet".to_string()
        } else {
            count(editor.count(), "level")
        };
        let details_note = if self.project == Some(UNMAPPED) {
            "Rename or duplicate"
        } else {
            "Rename, duplicate or delete"
        };
        let title = |text: &'static str| {
            div()
                .mb(px(6.))
                .ml(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let rule = || {
            div()
                .flex_none()
                .h(px(1.))
                .mt(px(20.))
                .mb(px(18.))
                .bg(t.line)
        };
        let content = if let Some(gone) = &self.gone {
            self.render_gone(gone, cx)
        } else if section == Section::Details {
            stack(0.).child(self.details.clone())
        } else if section == Section::Levels {
            stack(24.)
                .child(PageTitle::new("Log levels").about(
                    "Every log in this project uses these levels. A higher number is more severe. When a log uses a number that isn’t listed, the line takes the closest level below it.",
                ))
                .child(self.editor.clone())
        } else {
            self.format_page(cx)
        };
        let name = self.model.read(cx).current_name();

        page(cx)
            .child(
                Header::new("Project settings")
                    .when(!gone, |this| this.subtitle(name))
                    .leading(
                        Button::new("home", "All sources")
                            .link()
                            .underlined()
                            .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
                    )
                    .when(!gone, |this| {
                        this.child(
                            Button::new("viewer", "Done").primary().on_click(
                                cx.listener(|this, _, window, cx| this.finish(window, cx)),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        side_panel(cx)
                            .id("sections")
                            .overflow_y_scroll()
                            .w(px(320.))
                            .px(px(20.))
                            .py(px(24.))
                            .gap(px(2.))
                            .when(!gone, |this| {
                                this.child(title("Project"))
                                    .child(
                                        NavItem::new(
                                            "details",
                                            "Project details",
                                            section == Section::Details,
                                        )
                                        .note(details_note)
                                        .on_select(cx.listener(|this, _: &(), _, cx| {
                                            this.section = Section::Details;
                                            cx.notify();
                                        })),
                                    )
                                    .child(rule())
                                    .child(title("Formats"))
                                    .children(FORMATS.iter().enumerate().map(|(ix, format)| {
                                        NavItem::new(
                                            ("format", ix),
                                            format.name,
                                            section == Section::Format && ix == selected,
                                        )
                                        .when(ix == CUSTOM, |this| this.note("For anything else"))
                                        .on_select(cx.listener(move |this, _: &(), _, cx| {
                                            this.pick(ix, cx)
                                        }))
                                    }))
                                    .child(div().mt(px(10.)).mx(px(12.)).text_size(px(13.)).text_color(t.muted).child(
                                        "Each line is read by whichever format fits it, so one log can mix several. The format that fits a file’s first lines is tried first.",
                                    ))
                                    .child(rule())
                                    .child(title("Levels"))
                                    .child(
                                        NavItem::new(
                                            "levels",
                                            "Log levels",
                                            section == Section::Levels,
                                        )
                                        .note(levels_note)
                                        .on_select(cx.listener(|this, _: &(), _, cx| {
                                            this.section = Section::Levels;
                                            cx.notify();
                                        })),
                                    )
                            }),
                    )
                    .child(
                        div()
                            .id(("section", section as usize))
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .px(px(48.))
                            .py(px(36.))
                            .child(content.max_w(px(904.))),
                    ),
            )
    }
}
