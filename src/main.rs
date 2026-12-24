mod add;
mod convert;
mod home;
mod link;
mod model;
mod prefs;
mod question;
mod report;
mod settings;
mod ui;
mod viewer;

use std::{borrow::Cow, env, path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Global, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use pulse_core::{Keeper, Problem, Workspace};
use pulse_design::{AppFrame, Theme, app};
use pulse_engine::{Diagnostics, Engine, Parts};

use add::{Connect, Files};
use home::Home;
use model::Model;
use question::Questions;
use settings::Settings;
use viewer::Viewer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Home,
    Connect,
    Files,
    Viewer,
    Settings,
}

pub struct Go(pub Screen);

struct Running {
    engine: Option<Engine>,
    model: Entity<Model>,
    screen: Screen,
    matched: bool,
}

impl Global for Running {}

struct Unavailable(Problem);

impl Keeper for Unavailable {
    fn load(&mut self) -> Result<Workspace, Problem> {
        Err(self.0.clone())
    }

    fn save(&mut self, _: &Workspace) -> Result<(), Problem> {
        Ok(())
    }
}

fn log_path() -> Option<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME")?);
    Some(if cfg!(target_os = "macos") {
        home.join("Library/Logs/PulseReader/engine.log")
    } else {
        home.join(".local/state/pulsereader/engine.log")
    })
}

fn parts() -> Parts {
    let keeper: Box<dyn Keeper> = match pulse_settings::Database::open_default() {
        Ok(database) => Box::new(database),
        Err(problem) => Box::new(Unavailable(problem)),
    };
    Parts {
        this_computer: Arc::new(pulse_sources::LocalFiles::new()),
        servers: model::servers(),
        formats: pulse_parsers::built_in(convert::parser_zone()),
        keeper,
        diagnostics: log_path().map(Diagnostics::at),
        window: pulse_engine::WINDOW,
    }
}

struct Root {
    screen: Screen,
    home: Entity<Home>,
    connect: Entity<Connect>,
    files: Entity<Files>,
    viewer: Entity<Viewer>,
    settings: Entity<Settings>,
    questions: Entity<Questions>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Root {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let running = cx.global::<Running>();
        let (model, screen) = (running.model.clone(), running.screen);
        let home = cx.new(|cx| Home::new(model.clone(), window, cx));
        let connect = cx.new(|cx| Connect::new(model.clone(), window, cx));
        let files = cx.new(|cx| Files::new(model.clone(), window, cx));
        let viewer = cx.new(|cx| Viewer::new(model.clone(), window, cx));
        let settings = cx.new(|cx| Settings::new(model.clone(), window, cx));
        let questions = cx.new(|cx| Questions::new(model.clone(), window, cx));
        let subscriptions = vec![
            cx.subscribe(&home, Self::go),
            cx.subscribe(&connect, Self::go),
            cx.subscribe(&files, Self::go),
            cx.subscribe(&viewer, Self::go),
            cx.subscribe(&settings, Self::go),
        ];
        Self {
            screen,
            home,
            connect,
            files,
            viewer,
            settings,
            questions,
            _subscriptions: subscriptions,
        }
    }

    fn go<T>(&mut self, _: Entity<T>, event: &Go, cx: &mut Context<Self>) {
        self.show(event.0, cx);
    }

    fn show(&mut self, screen: Screen, cx: &mut Context<Self>) {
        if screen == Screen::Connect && self.screen != Screen::Connect {
            self.connect.update(cx, |connect, cx| connect.entered(cx));
        }
        self.screen = screen;
        cx.global_mut::<Running>().screen = screen;
        cx.notify();
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Screen::Viewer, cx);
        self.viewer
            .update(cx, |viewer, cx| viewer.focus_search(window, cx));
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let screen = div().size_full().min_h_0().map(|this| match self.screen {
            Screen::Home => this.child(self.home.clone()),
            Screen::Connect => this.child(self.connect.clone()),
            Screen::Files => this.child(self.files.clone()),
            Screen::Viewer => this.child(self.viewer.clone()),
            Screen::Settings => this.child(self.settings.clone()),
        });
        AppFrame::new().child(
            div()
                .relative()
                .size_full()
                .min_h_0()
                .child(screen)
                .child(self.questions.clone()),
        )
    }
}

fn load_fonts(cx: &App) {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/assets/fonts");
    let fonts: Vec<Cow<'static, [u8]>> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "ttf" || ext == "otf")
        })
        .filter_map(|path| std::fs::read(path).ok())
        .map(Cow::Owned)
        .collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("Couldn't load the fonts in {folder}: {error}");
    }
}

fn open_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(app::NAME.into()),
                ..Default::default()
            }),
            app_id: Some(app::NAME.into()),
            ..Default::default()
        },
        |window, cx| {
            match prefs::layout(cx).dark {
                Some(dark) => Theme::set_dark(dark, cx),
                None if !cx.global::<Running>().matched => {
                    app::match_system_appearance(window, cx);
                }
                None => {}
            }
            cx.global_mut::<Running>().matched = true;
            window
                .observe_window_appearance(|window, cx| {
                    if prefs::layout(cx).dark.is_none() {
                        app::match_system_appearance(window, cx);
                    }
                })
                .detach();
            cx.new(|cx| Root::new(window, cx))
        },
    )
    .detach_and_log_err(cx);
    cx.activate(true);
}

fn with_root(cx: &mut App, run: impl FnOnce(&mut Root, &mut Window, &mut Context<Root>) + 'static) {
    cx.defer(move |cx| {
        if cx.windows().is_empty() {
            open_window(cx);
        }
        let window = cx
            .active_window()
            .or_else(|| cx.windows().first().copied())
            .and_then(|window| window.downcast::<Root>());
        if let Some(window) = window {
            let _ = window.update(cx, run);
        }
    });
}

fn main() {
    let application = gpui_platform::application();
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_window(cx);
        }
    });
    application.run(move |cx: &mut App| {
        load_fonts(cx);
        pulse_design::init(false, cx);
        app::install(cx);
        prefs::install(cx);
        cx.on_action(|_: &app::OpenSettings, cx| {
            with_root(cx, |root, _, cx| root.show(Screen::Settings, cx));
        });
        cx.on_action(|_: &app::Find, cx| with_root(cx, Root::find));
        let engine = Engine::start(parts());
        let commands = engine.commands.clone();
        let updates = engine.updates.clone();
        let model = cx.new(|cx| Model::new(commands, updates, cx));
        cx.set_global(Running {
            engine: Some(engine),
            model,
            screen: Screen::Home,
            matched: false,
        });
        cx.on_app_quit(|cx| {
            if let Some(engine) = cx.global_mut::<Running>().engine.take() {
                engine.stop(Duration::from_secs(2));
            }
            async {}
        })
        .detach();
        open_window(cx);
    });
}
