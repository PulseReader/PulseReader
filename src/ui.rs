use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{App, Entity, IntoElement, SharedString, div, prelude::*, px};
use pulse_core::{Location, ProjectId, Source};
use pulse_design::*;

use crate::{model::Model, prefs};

pub fn page(cx: &App) -> gpui::Div {
    div().size_full().flex().flex_col().bg(cx.theme().ground)
}

pub fn stack(gap: f32) -> gpui::Div {
    div().flex().flex_col().gap(px(gap))
}

pub fn theme_button(cx: &App) -> IconButton {
    let dark = cx.theme().dark;
    let (icon, label) = if dark {
        (IconName::Sun, "Switch to light theme")
    } else {
        (IconName::Moon, "Switch to dark theme")
    };
    IconButton::new("theme", icon, label)
        .header()
        .on_click(move |_, _, cx| {
            Theme::set_dark(!dark, cx);
            prefs::keep(cx, |layout| layout.dark = Some(!dark));
        })
}

pub fn strip(text: impl Into<SharedString>, cx: &App, action: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(14.))
        .px(px(14.))
        .py(px(8.))
        .bg(cx.theme().band)
        .rounded(px(6.))
        .child(div().flex_1().min_w_0().child(text.into()))
        .child(action)
}

pub fn refusal(model: &Entity<Model>, cx: &App) -> Option<Toast> {
    let problem = model.read(cx).refused.clone()?;
    let model = model.clone();
    Some(
        Toast::new(problem.what, problem.next).child(
            Button::new("dismiss-refusal", "Dismiss")
                .link()
                .on_click(move |_, _, cx| model.update(cx, |model, cx| model.dismiss_refusal(cx))),
        ),
    )
}

pub fn sources_and_logs<'a>(logs: impl Iterator<Item = &'a Source>) -> String {
    let mut total = 0;
    let sources: HashSet<(ProjectId, &Location)> = logs
        .inspect(|_| total += 1)
        .map(|log| (log.project, &log.location))
        .collect();
    format!(
        "{}, {}",
        count(sources.len(), "source"),
        count(total, "log")
    )
}

pub fn now() -> Millis {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as Millis)
}

pub fn home_folder() -> Option<PathBuf> {
    std::env::home_dir()
}

pub fn short_path(path: &Path) -> String {
    home_folder()
        .and_then(|home| Some(Path::new("~").join(path.strip_prefix(home).ok()?)))
        .unwrap_or_else(|| path.to_path_buf())
        .display()
        .to_string()
}

pub fn long_path(text: &str) -> PathBuf {
    let text = text.trim();
    match (text.strip_prefix("~/"), home_folder()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(text),
    }
}

pub fn ago(at: Millis) -> String {
    let passed = (now() - at).max(0);
    if passed < MINUTE {
        "just now".to_string()
    } else if passed < HOUR {
        format!("{} ago", count((passed / MINUTE) as usize, "minute"))
    } else if passed < DAY {
        format!("{} ago", count((passed / HOUR) as usize, "hour"))
    } else {
        format!("{} ago", count((passed / DAY) as usize, "day"))
    }
}

pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1_000 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1_000.;
    let mut unit = 0;
    while size >= 1_000. && unit + 1 < UNITS.len() {
        size /= 1_000.;
        unit += 1;
    }
    if size < 10. {
        format!("{size:.1} {}", UNITS[unit])
    } else {
        format!("{size:.0} {}", UNITS[unit])
    }
}
