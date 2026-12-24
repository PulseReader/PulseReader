use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use gpui::{App, AppContext, Global, Task};
use pulse_settings::{Database, Layout};

const SETTLE: Duration = Duration::from_millis(400);

struct Prefs {
    layout: Layout,
    store: Arc<Mutex<Database>>,
    saving: Option<Task<()>>,
}

impl Global for Prefs {}

fn write(store: &Mutex<Database>, layout: &Layout) {
    let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
    if let Err(problem) = store.save_layout(layout) {
        eprintln!("{}", problem.what);
    }
}

pub fn install(cx: &mut App) {
    let Ok(store) = Database::open_default() else {
        return;
    };
    let layout = store.layout().unwrap_or_default();
    cx.set_global(Prefs {
        layout,
        store: Arc::new(Mutex::new(store)),
        saving: None,
    });
    cx.on_app_quit(|cx| {
        let prefs = cx.global::<Prefs>();
        write(&prefs.store, &prefs.layout);
        async {}
    })
    .detach();
}

pub fn layout(cx: &App) -> Layout {
    cx.try_global::<Prefs>()
        .map_or_else(Layout::default, |prefs| prefs.layout)
}

pub fn keep(cx: &mut App, change: impl FnOnce(&mut Layout)) {
    let Some(prefs) = cx.try_global::<Prefs>() else {
        return;
    };
    let mut layout = prefs.layout;
    change(&mut layout);
    if layout == prefs.layout {
        return;
    }
    let store = prefs.store.clone();
    let timer = cx.background_executor().timer(SETTLE);
    let saving = cx.background_spawn(async move {
        timer.await;
        write(&store, &layout);
    });
    let prefs = cx.global_mut::<Prefs>();
    prefs.layout = layout;
    prefs.saving = Some(saving);
}
