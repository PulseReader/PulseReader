mod cloud;
mod folders;

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    App, Context, Entity, EventEmitter, ExternalPaths, Focusable as _, FontWeight,
    PathPromptOptions, ScrollHandle, SharedString, Subscription, Window, div, point, prelude::*,
    px,
};
use pulse_core::{Load, Location, ProjectId, Server, SignIn, base_name};
use pulse_design::*;
use pulse_engine::{Command, Update};

use crate::{
    Go, Screen,
    model::{Model, ModelEvent},
    ui::{long_path, page, short_path, size_text, stack},
};
use cloud::{CloudForm, sign_note};
use folders::{Picks, up_from};

const LINES: usize = 10_000;

const UNREADABLE: &str = "You can’t read this";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Local,
    Host(usize),
    New,
    Bucket(usize),
    NewBucket,
}

fn sign_in_note(server: &Server) -> String {
    match &server.sign_in {
        SignIn::Agent => format!("{}, uses your SSH agent", server.user),
        SignIn::KeyFile(_) => format!("{}, uses a key file", server.user),
        SignIn::Password => format!("{}, uses a password", server.user),
    }
}

pub struct Connect {
    model: Entity<Model>,
    creating: Option<Entity<ProjectForm>>,
    _form: Option<Subscription>,
    mode: Mode,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    user: Entity<TextInput>,
    key: Entity<TextInput>,
    folder: Entity<TextInput>,
    auth: usize,
    problem: SharedString,
    connecting: Option<String>,
    stalled: bool,
    cloud: CloudForm,
    chosen: Vec<(PathBuf, u64)>,
    span: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Go> for Connect {}

impl Connect {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |label: &'static str, text: &'static str| {
            cx.new(|cx| TextInput::new(label, window, cx).mono().with_text(text))
        };
        let host = input("Host", "");
        let port = input("Port", "22");
        let user = input("User", "");
        let key = input("Private key file", "~/.ssh/id_ed25519");
        let folder = input("Folder to look in", "/var/log");
        let cloud = CloudForm::new(window, cx);
        let mut subscriptions: Vec<Subscription> = [&host, &port, &user, &key, &folder]
            .into_iter()
            .cloned()
            .chain(cloud.inputs())
            .map(|input| {
                cx.subscribe(&input, |this, _, event, cx| {
                    if *event == TextInputEvent::Changed {
                        this.problem = SharedString::default();
                        cx.notify();
                    }
                })
            })
            .collect();
        for input in cloud.inputs() {
            subscriptions.push(cx.subscribe(&input, |this, input, event, cx| match event {
                TextInputEvent::Changed if input == this.cloud.address() => this.absorb_address(cx),
                TextInputEvent::Submitted => this.connect_cloud(cx),
                _ => {}
            }));
        }
        subscriptions.push(cx.observe(&model, |this, model, cx| {
            if model.read(cx).problem.is_some() {
                this.stalled = true;
            }
            cx.notify();
        }));
        subscriptions.push(cx.subscribe(&model, |this, _, event, cx| {
            let ModelEvent::Arrived(update) = event else {
                return;
            };
            if let Update::Connected(name) = update.as_ref()
                && this.connecting.as_deref() == Some(name)
            {
                this.connecting = None;
                let location = Location::Server(name.clone());
                let folder = this.folder.read(cx).text().trim().to_string();
                this.model.update(cx, |model, cx| {
                    let warning = model.problem.clone();
                    model.browse(location, folder, cx);
                    model.problem = warning;
                });
                cx.emit(Go(Screen::Files));
            }
            if let Update::BucketConnected(name) = update.as_ref()
                && this.connecting.as_deref() == Some(name)
            {
                this.connecting = None;
                let location = Location::Cloud(name.clone());
                let folder = this.cloud.opening.clone();
                this.model.update(cx, |model, cx| {
                    let warning = model.problem.clone();
                    model.browse(location, folder, cx);
                    model.problem = warning;
                });
                cx.emit(Go(Screen::Files));
            }
        }));
        Self {
            model,
            creating: None,
            _form: None,
            mode: Mode::Local,
            host,
            port,
            user,
            key,
            folder,
            auth: 0,
            problem: SharedString::default(),
            connecting: None,
            stalled: false,
            cloud,
            chosen: Vec::new(),
            span: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn entered(&mut self, cx: &mut Context<Self>) {
        self.problem = SharedString::default();
        self.connecting = None;
        if let Mode::Bucket(at) = self.mode
            && self.model.read(cx).workspace.buckets.len() <= at
        {
            self.mode = Mode::Local;
        }
        self.model.update(cx, |model, cx| {
            model.dismiss_problem(cx);
            model.send(Command::ListServers);
        });
        cx.notify();
    }

    fn browse(
        &mut self,
        options: PathPromptOptions,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Context<Self>) + 'static,
    ) {
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(picked) = picked.await else { return };
            this.update(cx, |this, cx| {
                match picked {
                    Ok(Some(paths)) => {
                        this.problem = SharedString::default();
                        done(this, paths, cx);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        this.problem = format!("The file picker couldn’t open: {error}").into()
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn browse_key(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use this key".into()),
        };
        self.browse(options, cx, |this, paths, cx| {
            if let Some(path) = paths.first() {
                this.key
                    .update(cx, |input, cx| input.set_text(short_path(path), cx));
            }
        });
    }

    fn browse_logs(&mut self, folders: bool, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: !folders,
            prompt: Some("Choose".into()),
        };
        self.browse(options, cx, |this, paths, cx| this.choose(paths, cx));
    }

    fn choose(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(folder) = paths.iter().find(|path| path.is_dir()) {
            let folder = folder.display().to_string();
            self.model.update(cx, |model, cx| {
                model.browse(Location::ThisComputer, folder, cx)
            });
            cx.emit(Go(Screen::Files));
            return;
        }
        for path in paths {
            if self.chosen.iter().all(|(held, _)| *held != path) {
                let size = log_size(&path);
                self.chosen.push((path, size));
            }
        }
        cx.notify();
    }

    fn add_chosen(&mut self, cx: &mut Context<Self>) {
        let paths = std::mem::take(&mut self.chosen)
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        let load = load_for(self.span.take());
        self.model.update(cx, |model, cx| {
            let project = model.current();
            model.send(Command::AddFiles {
                project,
                paths,
                load,
            });
            model.open(project, None, cx);
        });
        cx.emit(Go(Screen::Viewer));
    }

    fn start_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.model.read(cx).names(None);
        let form = cx.new(|cx| ProjectForm::new(names, window, cx));
        self._form = Some(cx.subscribe(&form, |this, _, event, cx| {
            if let ProjectFormEvent::Submitted(name) = event {
                this.model
                    .update(cx, |model, cx| model.create_project(name.clone(), cx));
            }
            this.creating = None;
            this._form = None;
            cx.notify();
        }));
        self.creating = Some(form);
        cx.notify();
    }

    fn project_picker(&self, cx: &mut Context<Self>) -> gpui::Div {
        let model = self.model.read(cx);
        let current = model.current();
        let ids: Rc<Vec<ProjectId>> =
            Rc::new(model.workspace.projects.iter().map(|p| p.id).collect());
        let selected = ids.iter().position(|id| *id == current).unwrap_or(0);
        let this = cx.entity();
        stack(10.)
            .child(Field::new(
                "Add to project",
                div().flex().child(
                    Select::new("project", "Add to project", model.names(None), selected)
                        .field(px(320.))
                        .on_change(cx.listener(move |this, ix: &usize, _, cx| {
                            if let Some(id) = ids.get(*ix).copied() {
                                this.model.update(cx, |model, cx| model.use_project(id, cx));
                            }
                        }))
                        .command("New project", move |_, window, cx| {
                            this.update(cx, |this, cx| this.start_project(window, cx))
                        }),
                ),
            ))
            .children(self.creating.clone())
    }

    fn pick(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.problem = SharedString::default();
        self.connecting = None;
        let server = match mode {
            Mode::Local => return cx.notify(),
            Mode::Bucket(at) => {
                self.pick_bucket(Some(at), cx);
                return cx.notify();
            }
            Mode::NewBucket => {
                self.pick_bucket(None, cx);
                return cx.notify();
            }
            Mode::Host(ix) => self.model.read(cx).servers.get(ix).cloned(),
            Mode::New => None,
        };
        let (host, port, user) = match &server {
            Some(server) => (
                server.host.clone(),
                server.port.to_string(),
                server.user.clone(),
            ),
            None => (String::new(), "22".to_string(), String::new()),
        };
        match server.map(|server| server.sign_in) {
            Some(SignIn::KeyFile(path)) => {
                self.auth = 1;
                self.key
                    .update(cx, |input, cx| input.set_text(short_path(&path), cx));
            }
            Some(SignIn::Password) => self.auth = 2,
            _ => self.auth = 0,
        }
        self.host.update(cx, |input, cx| input.set_text(host, cx));
        self.port.update(cx, |input, cx| input.set_text(port, cx));
        self.user.update(cx, |input, cx| input.set_text(user, cx));
        cx.notify();
    }

    fn server(&self, cx: &Context<Self>) -> Result<Server, SharedString> {
        let text = |input: &Entity<TextInput>| input.read(cx).text().trim().to_string();
        let (host, user, port) = (text(&self.host), text(&self.user), text(&self.port));
        if host.is_empty() {
            return Err("Enter a host to connect to.".into());
        }
        if user.is_empty() {
            return Err("Enter a user to sign in as.".into());
        }
        let port: u16 = port
            .parse()
            .ok()
            .filter(|port| *port > 0)
            .ok_or("Enter a port from 1 to 65535.")?;
        let sign_in = match self.auth {
            1 => {
                let key = text(&self.key);
                if key.is_empty() {
                    return Err("Choose a private key file.".into());
                }
                SignIn::KeyFile(long_path(&key))
            }
            2 => SignIn::Password,
            _ => SignIn::Agent,
        };
        let known = match self.mode {
            Mode::Host(ix) => self.model.read(cx).servers.get(ix),
            _ => None,
        };
        let name = known
            .filter(|server| server.host == host && server.user == user && server.port == port)
            .map_or_else(|| host.clone(), |server| server.name.clone());
        Ok(Server {
            name,
            host,
            port,
            user,
            sign_in,
        })
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        match self.server(cx) {
            Ok(server) => {
                self.problem = SharedString::default();
                self.connecting = Some(server.name.clone());
                self.stalled = false;
                self.model.update(cx, |model, cx| {
                    model.dismiss_problem(cx);
                    model.send(Command::Connect(server));
                });
            }
            Err(problem) => self.problem = problem,
        }
        cx.notify();
    }

    fn local(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = cx.theme().clone();
        let project = self.model.read(cx).current_name();
        let add = match self.chosen.len() {
            0 => None,
            n => Some(format!("Add {} to {project}", count(n, "file"))),
        };
        stack(20.)
            .child(PageTitle::new("Open logs on this computer"))
            .child(
                stack(14.)
                    .items_start()
                    .px(px(32.))
                    .py(px(56.))
                    .border_2()
                    .border_dashed()
                    .border_color(t.muted)
                    .rounded(px(8.))
                    .drag_over::<ExternalPaths>({
                        let band = t.band;
                        move |style, _, _, _| style.bg(band)
                    })
                    .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                        this.choose(dropped.paths().to_vec(), cx);
                    }))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("Drop log files or a folder here"),
                    )
                    .child(div().text_color(t.muted).child(
                        "Pick any one file from a set. Its rotated siblings, such as app.log.1 and app.log.2.gz, are found for you.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(
                                Button::new("files", "Choose files")
                                    .primary()
                                    .size(ButtonSize::Medium)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.browse_logs(false, cx)
                                    })),
                            )
                            .child(
                                Button::new("folder", "Choose folder")
                                    .size(ButtonSize::Medium)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.browse_logs(true, cx)
                                    })),
                            ),
                    ),
            )
            .children(
                (!self.problem.is_empty())
                    .then(|| div().text_color(t.error).child(self.problem.clone())),
            )
            .children((!self.chosen.is_empty()).then(|| {
                stack(0.)
                    .child(
                        div()
                            .pb(px(6.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Chosen"),
                    )
                    .children(self.chosen.iter().enumerate().map(|(ix, (path, size))| {
                        let name = short_path(path);
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .py(px(6.))
                            .border_t_1()
                            .border_color(t.line)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(t.mono_font.clone())
                                    .text_size(px(13.))
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(13.))
                                    .text_color(t.muted)
                                    .child(size_text(*size)),
                            )
                            .child(
                                Button::new(("chosen", ix), "Remove")
                                    .link()
                                    .muted()
                                    .aria_label(format!("Remove {name}"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.chosen.remove(ix);
                                        cx.notify();
                                    })),
                            )
                    }))
            }))
            .children((!self.chosen.is_empty()).then(|| {
                let sizes: Vec<u64> = self.chosen.iter().map(|(_, size)| *size).collect();
                let this = cx.entity();
                how_far(self.span.unwrap_or(0), reads(&sizes), move |ix, _, cx| {
                    this.update(cx, |this, cx| {
                        this.span = Some(ix);
                        cx.notify();
                    })
                })
            }))
            .children(add.map(|label| {
                div().flex().child(
                    Button::new("add-files", label)
                        .primary()
                        .icon(IconName::Plus)
                        .size(ButtonSize::Large)
                        .on_click(cx.listener(|this, _, _, cx| this.add_chosen(cx))),
                )
            }))
    }

    fn remote(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = cx.theme().clone();
        let title = match self.mode {
            Mode::Host(ix) => format!(
                "Connect to {}",
                self.model
                    .read(cx)
                    .servers
                    .get(ix)
                    .map_or("the server", |server| server.name.as_str())
            ),
            _ => "Connect to a new server".to_string(),
        };
        let failed = self
            .model
            .read(cx)
            .problem
            .as_ref()
            .map(|p| format!("{} {}", p.what, p.next));
        let problem: SharedString = if self.problem.is_empty() {
            failed.map(SharedString::from).unwrap_or_default()
        } else {
            self.problem.clone()
        };
        let auth = self.auth;
        stack(24.)
            .child(PageTitle::new(title).about(
                "Lines stream over SSH. Nothing is installed or changed on the server.",
            ))
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .child(div().flex_1().child(Field::new("Host", self.host.clone())))
                    .child(div().w(px(90.)).child(Field::new("Port", self.port.clone())))
                    .child(div().w(px(180.)).child(Field::new("User", self.user.clone()))),
            )
            .child(Field::new(
                "Sign in with",
                stack(10.)
                    .pt(px(3.))
                    .child(div().flex().gap(px(6.)).children(
                        ["SSH agent", "Key file", "Password"]
                            .into_iter()
                            .enumerate()
                            .map(|(ix, name)| {
                                Radio::new(("auth", ix), name, auth == ix)
                                    .boxed()
                                    .on_select(cx.listener(move |this, _: &(), _, cx| {
                                        this.auth = ix;
                                        this.problem = SharedString::default();
                                        cx.notify();
                                    }))
                            }),
                    ))
                    .child(match auth {
                        0 => div()
                            .text_color(t.muted)
                            .child("Uses the keys already unlocked in your SSH agent."),
                        1 => stack(6.)
                            .child(
                                div().flex().gap(px(8.)).child(self.key.clone()).child(
                                    Button::new("browse", "Browse")
                                        .size(ButtonSize::Medium)
                                        .aria_label("Browse for a private key file")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.browse_key(cx)),
                                        ),
                                ),
                            )
                            .when(cfg!(target_os = "macos"), |this| {
                                this.child(div().text_size(px(13.)).text_color(t.muted).child(
                                    "The .ssh folder is hidden. Press Command-Shift-Period in the file picker to show it.",
                                ))
                            }),
                        _ => div().text_color(t.muted).child(
                            "You’ll be asked for the password when you connect. It’s saved in your system keychain.",
                        ),
                    }),
            ))
            .child(Field::new("Folder to look in", self.folder.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(if self.connecting.is_some() && !self.stalled {
                        div().text_color(t.muted).child("Connecting").into_any_element()
                    } else {
                        Button::new("connect", "Connect")
                            .primary()
                            .size(ButtonSize::Large)
                            .on_click(cx.listener(|this, _, _, cx| this.connect(cx)))
                            .into_any_element()
                    })
                    .child(div().text_color(t.error).child(problem)),
            )
    }
}

impl Render for Connect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let mode = self.mode;
        let picker = self.project_picker(cx);
        let known: Vec<(String, String)> = self
            .model
            .read(cx)
            .servers
            .iter()
            .map(|server| (server.name.clone(), sign_in_note(server)))
            .collect();
        let none = known.is_empty();
        let servers: Vec<_> = known
            .into_iter()
            .enumerate()
            .map(|(ix, (name, note))| {
                NavItem::new(("host", ix), name, mode == Mode::Host(ix))
                    .note(note)
                    .on_select(
                        cx.listener(move |this, _: &(), _, cx| this.pick(Mode::Host(ix), cx)),
                    )
            })
            .collect();
        let body = match mode {
            Mode::Local => self.local(cx),
            Mode::Host(_) | Mode::New => self.remote(cx),
            Mode::Bucket(_) | Mode::NewBucket => self.cloud_body(cx),
        };
        let saved: Vec<(String, String)> = self
            .model
            .read(cx)
            .workspace
            .buckets
            .iter()
            .map(|bucket| (bucket.name.clone(), sign_note(bucket)))
            .collect();
        let buckets: Vec<_> = saved
            .into_iter()
            .enumerate()
            .map(|(at, (name, note))| {
                NavItem::new(("bucket", at), name, mode == Mode::Bucket(at))
                    .note(note)
                    .on_select(
                        cx.listener(move |this, _: &(), _, cx| this.pick(Mode::Bucket(at), cx)),
                    )
            })
            .collect();

        page(cx)
            .child(
                Header::new("Add source").child(
                    Button::new("cancel", "Cancel")
                        .cancel()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Go(Screen::Home)))),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        side_panel(cx)
                            .id("places")
                            .overflow_y_scroll()
                            .w(px(320.))
                            .px(px(20.))
                            .py(px(28.))
                            .gap(px(24.))
                            .child(
                                NavItem::new("local", "This computer", mode == Mode::Local)
                                    .note("Open files or a folder")
                                    .on_select(cx.listener(|this, _: &(), _, cx| {
                                        this.pick(Mode::Local, cx)
                                    })),
                            )
                            .child(
                                stack(2.)
                                    .child(
                                        div()
                                            .ml(px(12.))
                                            .mb(px(6.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("SSH servers"),
                                    )
                                    .children(servers)
                                    .child(
                                        NavItem::new("new", "New server", mode == Mode::New)
                                            .accent()
                                            .on_select(cx.listener(|this, _: &(), _, cx| {
                                                this.pick(Mode::New, cx)
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .mx(px(12.))
                                    .text_size(px(13.))
                                    .text_color(t.muted)
                                    .child(if none {
                                        "No servers in your ~/.ssh/config yet."
                                    } else {
                                        "Servers in your ~/.ssh/config appear here automatically."
                                    }),
                            )
                            .child(
                                stack(2.)
                                    .child(
                                        div()
                                            .ml(px(12.))
                                            .mb(px(6.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Cloud storage"),
                                    )
                                    .children(buckets)
                                    .child(
                                        NavItem::new(
                                            "new-bucket",
                                            "New bucket",
                                            mode == Mode::NewBucket,
                                        )
                                        .accent()
                                        .on_select(
                                            cx.listener(|this, _: &(), window, cx| {
                                                this.pick(Mode::NewBucket, cx);
                                                let address = this.cloud.address();
                                                window.focus(&address.focus_handle(cx), cx);
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("form")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .px(px(56.))
                            .py(px(36.))
                            .child(stack(28.).max_w(px(600.)).child(picker).child(body)),
                    ),
            )
    }
}

fn log_size(path: &Path) -> u64 {
    let base = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(base_name);
    let (Some(folder), Some(base)) = (path.parent(), base) else {
        return 0;
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| base_name(name) == base)
        })
        .filter_map(|entry| fs::metadata(entry.path()).ok())
        .filter(|held| held.is_file())
        .map(|held| held.len())
        .sum()
}

fn load_for(picked: Option<usize>) -> Load {
    match picked {
        None | Some(0) => Load::LastLines(LINES),
        Some(1) => Load::Last(DAY),
        Some(_) => Load::Everything,
    }
}

fn reads(sizes: &[u64]) -> String {
    if sizes.is_empty() {
        "Reads every selected file".to_string()
    } else {
        format!("Reads all {}", size_text(sizes.iter().sum()))
    }
}

fn how_far(
    span: usize,
    everything: String,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let spans = [
        (
            "Last 10,000 lines",
            "Starts quickly. Older lines load as you scroll up".to_string(),
        ),
        (
            "Last 24 hours",
            "Reads only the files that cover this time".to_string(),
        ),
        ("Everything selected", everything),
    ];
    let on_pick = Rc::new(on_pick);
    stack(14.)
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("How far back to load"),
        )
        .children(spans.into_iter().enumerate().map(|(ix, (name, about))| {
            let on_pick = on_pick.clone();
            Radio::new(("span", ix), name, span == ix)
                .note(about)
                .on_select(move |_: &(), window, cx| on_pick(ix, window, cx))
        }))
}

pub struct Files {
    model: Entity<Model>,
    path: Entity<TextInput>,
    find: Entity<TextInput>,
    shown_for: Option<(Location, String)>,
    picks: Picks,
    scroll: ScrollHandle,
    open: HashSet<String>,
    span: Option<usize>,
    follow: bool,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<Go> for Files {}

fn covers(set: &pulse_core::FileSet) -> String {
    let near = crate::ui::now();
    let clock = Clock::LOCAL;
    match set.covers {
        Some((from, to)) => format!("{} to {}", clock.short(from, near), clock.short(to, near)),
        None => {
            let newest = set.files.iter().filter_map(|f| f.modified).max();
            newest.map_or_else(String::new, |at| {
                format!("Changed {}", clock.short(at, near))
            })
        }
    }
}

impl Files {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = cx.new(|cx| {
            TextInput::new("Folder", window, cx)
                .mono()
                .placeholder("Type a folder and press Return")
        });
        let find = cx.new(|cx| {
            TextInput::new("Find a log by name", window, cx)
                .icon(IconName::Search)
                .placeholder("Find a log by name")
        });
        let subscriptions = [
            cx.subscribe(&find, |_, _, _, cx| cx.notify()),
            cx.subscribe(&path, |this, path, event, cx| {
                if *event == TextInputEvent::Submitted
                    && let Some((location, _)) = this.shown_for.clone()
                {
                    let typed = path.read(cx).text();
                    let folder = match location {
                        Location::Cloud(_) => typed.trim().trim_matches('/').to_string(),
                        Location::Server(_) => typed.trim().to_string(),
                        Location::ThisComputer => long_path(typed).display().to_string(),
                    };
                    this.model
                        .update(cx, |model, cx| model.browse(location, folder, cx));
                }
            }),
            cx.observe(&model, |this, model, cx| {
                this.follow_listing(&model, cx);
                cx.notify();
            }),
        ];
        Self {
            model,
            path,
            find,
            shown_for: None,
            picks: Picks::default(),
            scroll: ScrollHandle::new(),
            open: HashSet::new(),
            span: None,
            follow: true,
            _subscriptions: subscriptions,
        }
    }

    pub fn forget_picks(&mut self) {
        self.picks.clear();
    }

    fn follow_listing(&mut self, model: &Entity<Model>, cx: &mut Context<Self>) {
        let model = model.read(cx);
        let wanted = model.browsing.clone().or_else(|| {
            model
                .listing
                .as_ref()
                .map(|l| (l.location.clone(), l.folder.clone()))
        });
        let Some(wanted) = wanted else { return };
        if self.shown_for.as_ref() == Some(&wanted) {
            return;
        }
        if matches!(&self.shown_for, Some((shown, _)) if *shown != wanted.0) {
            self.picks.clear();
        }
        let text = match &wanted.0 {
            Location::ThisComputer => short_path(&PathBuf::from(&wanted.1)),
            Location::Server(_) | Location::Cloud(_) => wanted.1.clone(),
        };
        self.shown_for = Some(wanted);
        self.open.clear();
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.path.update(cx, |input, cx| input.set_text(text, cx));
        self.find.update(cx, |input, cx| input.set_text("", cx));
    }

    fn pick(&mut self, names: &[String], on: bool, cx: &mut Context<Self>) {
        if let Some(listing) = &self.model.read(cx).listing {
            for set in listing.sets.iter().filter(|set| names.contains(&set.name)) {
                self.picks.put(&listing.folder, set, on);
            }
        }
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some((location, _)) = self.shown_for.clone() else {
            return;
        };
        let load = load_for(self.span);
        let follow = self.follow;
        let sets = self.picks.take();
        self.model.update(cx, |model, cx| {
            model.listing = None;
            let project = model.current();
            if !follow {
                model.quiet(
                    project,
                    location.clone(),
                    sets.iter().map(|set| set.name.clone()).collect(),
                );
            }
            match location {
                Location::ThisComputer => model.send(Command::AddFiles {
                    project,
                    paths: sets
                        .iter()
                        .filter_map(|set| set.files.first())
                        .map(|file| PathBuf::from(&file.path))
                        .collect(),
                    load,
                }),
                location => model.send(Command::AddRemote {
                    project,
                    location,
                    sets,
                    load,
                }),
            }
            model.open(project, None, cx);
        });
        cx.emit(Go(Screen::Viewer));
    }
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let find = self.find.read(cx).text().to_lowercase();
        let model = self.model.read(cx);
        let location = self.shown_for.as_ref().map(|shown| shown.0.clone());
        let (title, subtitle) = match &location {
            Some(Location::Server(name)) => (
                format!("Choose logs on {name}"),
                model
                    .servers
                    .iter()
                    .find(|server| server.name == *name)
                    .map(|server| format!("Connected as {}", server.user)),
            ),
            Some(Location::Cloud(name)) => (
                format!("Choose logs in {name}"),
                model
                    .workspace
                    .buckets
                    .iter()
                    .find(|bucket| bucket.name == *name)
                    .map(|bucket| bucket.provider.label().to_string()),
            ),
            _ => ("Choose logs on this computer".to_string(), None),
        };
        let listed = model.listing.as_ref();
        let waiting = model.browsing.is_some();
        let failed = model
            .problem
            .as_ref()
            .map(|p| format!("{} {}", p.what, p.next));
        let project = model.current_name();
        let empty = Vec::new();
        let all = listed.map_or(&empty, |listing| &listing.sets);
        let seen: Vec<_> = all
            .iter()
            .filter(|set| {
                std::iter::once(&set.name)
                    .chain(set.files.iter().map(|f| &f.name))
                    .any(|name| name.to_lowercase().contains(find.trim()))
            })
            .collect();
        let names: Rc<Vec<String>> = Rc::new(seen.iter().map(|set| set.name.clone()).collect());
        let remote = matches!(location, Some(Location::Server(_) | Location::Cloud(_)));
        let up = self
            .shown_for
            .as_ref()
            .and_then(|(location, folder)| up_from(location, folder));
        let now = crate::ui::now();
        let shown: Vec<FileSet> = seen
            .iter()
            .map(|set| {
                let on = self.picks.holds(set);
                FileSet {
                    name: set.name.clone().into(),
                    covers: covers(set).into(),
                    size: size_text(set.files.iter().map(|f| f.size).sum()).into(),
                    format: set.format.clone().unwrap_or_default().into(),
                    open: self.open.contains(&set.name),
                    files: set
                        .files
                        .iter()
                        .map(|file| RemoteFile {
                            name: file.name.clone().into(),
                            covers: file
                                .modified
                                .map(|at| Clock::LOCAL.short(at, now))
                                .unwrap_or_default()
                                .into(),
                            size: size_text(file.size).into(),
                            note: if !file.can_read {
                                UNREADABLE
                            } else if unpacked_name(&file.name) != file.name {
                                "Compressed"
                            } else {
                                ""
                            }
                            .into(),
                            on: on && file.can_read,
                        })
                        .collect(),
                }
            })
            .collect();
        let picked = self.picks.sizes();
        let total = size_text(picked.iter().sum());
        let outside = listed.is_some_and(|listing| {
            let here = listing.sets.iter().filter(|set| self.picks.holds(set));
            self.picks.len() > here.count()
        });
        let (summary, about) = match picked.len() {
            0 => (
                "Select a log to load".to_string(),
                "Rotated files are grouped with the log they came from.".to_string(),
            ),
            n => (
                format!("{} selected", count(n, "file")),
                match self.picks.folders() {
                    1 if outside => format!("{total} in all, in another folder"),
                    1 => format!("{total} in all"),
                    folders => format!("{total} in all, from {}", count(folders, "folder")),
                },
            ),
        };
        let span = self.span.unwrap_or(0);
        let everything = reads(&picked);
        let warning = listed
            .and(failed.clone())
            .map(|warning| div().text_color(t.error).child(warning));
        let tiles = location
            .as_ref()
            .zip(listed)
            .filter(|_| remote)
            .and_then(|(location, listing)| self.folder_tiles(location, listing, cx));
        let body = if waiting {
            div()
                .text_color(t.muted)
                .child("Reading the folder")
                .into_any_element()
        } else if listed.is_none() {
            div()
                .child(failed.unwrap_or_else(|| "Choose a folder to look in.".to_string()))
                .into_any_element()
        } else if all.is_empty() {
            div()
                .child(if tiles.is_some() {
                    "There are no log files here. Open a folder above to find more."
                } else {
                    "There are no log files in this folder."
                })
                .into_any_element()
        } else if shown.is_empty() {
            div()
                .child(format!(
                    "No log in this folder has “{}” in its name.",
                    self.find.read(cx).text()
                ))
                .into_any_element()
        } else {
            let readable: Vec<bool> = shown
                .iter()
                .filter(|set| set.files.iter().any(|file| file.note != UNREADABLE))
                .map(|set| set.files.iter().any(|file| file.on))
                .collect();
            let all = Check::of(readable.iter().filter(|on| **on).count(), readable.len());
            FileSetTable::new(shown)
                .all(all)
                .on_event(cx.listener(move |this, event: &FileSetEvent, _, cx| {
                    match *event {
                        FileSetEvent::Expand { set, open } => {
                            let name = names[set].clone();
                            if open {
                                this.open.insert(name);
                            } else {
                                this.open.remove(&name);
                            }
                        }
                        FileSetEvent::ToggleAll { on } => this.pick(&names, on, cx),
                        FileSetEvent::ToggleSet { set, on }
                        | FileSetEvent::ToggleFile { set, on, .. } => {
                            this.pick(std::slice::from_ref(&names[set]), on, cx)
                        }
                    }
                    cx.notify();
                }))
                .into_any_element()
        };

        let cloud = matches!(location, Some(Location::Cloud(_))) && !waiting && listed.is_some();

        page(cx)
            .child(
                Header::new(title)
                    .when_some(subtitle, |this, subtitle| this.subtitle(subtitle))
                    .leading(
                        Button::new("back", "Back")
                            .link()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Go(Screen::Connect)))),
                    )
                    .child(
                        Button::new("cancel", "Cancel")
                            .cancel()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Go(Screen::Home)))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        stack(18.)
                            .id("sets")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(28.))
                            .py(px(24.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .when(remote, |this| {
                                        this.child(
                                            Button::new("up", "Up one folder")
                                                .icon(IconName::ChevronUp)
                                                .disabled(up.is_none())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(folder) = up.clone()
                                                        && let Some((location, _)) =
                                                            this.shown_for.clone()
                                                    {
                                                        this.open_folder(location, folder, cx)
                                                    }
                                                })),
                                        )
                                    })
                                    .child(div().flex_1().child(self.path.clone()))
                                    .child(div().w(px(300.)).child(self.find.clone())),
                            )
                            .children(warning)
                            .children(tiles)
                            .child(body),
                    )
                    .child(
                        stack(26.)
                            .flex_none()
                            .w(px(340.))
                            .h_full()
                            .p(px(28.))
                            .bg(t.chrome)
                            .border_l_1()
                            .border_color(t.line)
                            .child(
                                stack(4.)
                                    .child(
                                        div()
                                            .text_size(px(22.))
                                            .line_height(px(27.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(summary),
                                    )
                                    .child(div().text_color(t.muted).child(about))
                                    .when(outside, |this| {
                                        this.child(
                                            div().flex().ml(px(-5.)).child(
                                                Button::new("clear", "Clear selection")
                                                    .link()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.picks.clear();
                                                        cx.notify();
                                                    })),
                                            ),
                                        )
                                    }),
                            )
                            .child({
                                let this = cx.entity();
                                how_far(span, everything, move |ix, _, cx| {
                                    this.update(cx, |this, cx| {
                                        this.span = Some(ix);
                                        cx.notify();
                                    })
                                })
                            })
                            .child(
                                Checkbox::new("follow", self.follow)
                                    .label("Follow new lines")
                                    .note("Keeps following when the log rotates and reconnects if the connection drops")
                                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                                        this.follow = *on;
                                        cx.notify();
                                    })),
                            )
                            .when(!picked.is_empty(), |this| {
                                this.child(
                                    div().flex().child(
                                        Button::new("load", format!("Add to {project}"))
                                            .primary()
                                            .icon(IconName::Plus)
                                            .size(ButtonSize::Large)
                                            .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                                    ),
                                )
                            })
                            .when(cloud, |this| {
                                this.child(
                                    stack(6.)
                                        .child(
                                            div().flex().child(
                                                Button::new(
                                                    "every-file",
                                                    "Add every file in this folder",
                                                )
                                                .size(ButtonSize::Medium)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.add_folder(cx)
                                                })),
                                            ),
                                        )
                                        .child(div().text_size(px(13.)).text_color(t.muted).child(
                                            "Includes folders inside it, and reads new files as they arrive.",
                                        )),
                                )
                            }),
                    ),
            )
    }
}
