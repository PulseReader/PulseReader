use std::{rc::Rc, sync::Arc};

use gpui::SharedString;
use pulse_core as core;
use pulse_design as design;

use crate::ui::now;

pub fn parser_zone() -> core::Clock {
    core::Clock::minutes(design::Clock::LOCAL.offset_at(now()) / design::MINUTE)
}

pub fn line_key(id: core::LineId) -> u128 {
    let limit = 1i64 << 42;
    let at = (id.at.clamp(-limit, limit - 1) + limit) as u128;
    let source = u128::from(id.source.0) & ((1 << 23) - 1);
    let file = u128::from(id.file) & ((1 << 14) - 1);
    let offset = u128::from(id.offset) & ((1 << 48) - 1);
    at << 85 | source << 62 | file << 48 | offset
}

pub fn key_line(key: u128) -> core::LineId {
    let limit = 1i64 << 42;
    core::LineId {
        at: (key >> 85) as i64 - limit,
        source: core::SourceId((key >> 62) as u32 & ((1 << 23) - 1)),
        file: (key >> 48) as u32 & ((1 << 14) - 1),
        offset: key as u64 & ((1 << 48) - 1),
    }
}

pub fn severity(severity: &core::Severity) -> design::Severity {
    match severity {
        core::Severity::Number(n) => design::Severity::Number(*n),
        core::Severity::Name(name) => design::Severity::Name(name.clone()),
    }
}

pub fn line(line: &core::Line, source: SharedString, file: SharedString) -> Rc<design::LogLine> {
    Rc::new(design::LogLine {
        id: line_key(line.id),
        at: line.id.at,
        severity: line.severity.as_ref().map(severity),
        source,
        file,
        message: SharedString::from(line.message.clone()),
        fields: line
            .fields
            .iter()
            .map(|(name, value)| {
                (
                    SharedString::from(name.clone()),
                    SharedString::from(Arc::<str>::from(value)),
                )
            })
            .collect(),
        raw: SharedString::from(line.raw.clone()),
    })
}

pub fn level(level: &core::Level) -> design::Level {
    design::Level::new(
        level.severity,
        level.name.clone(),
        level.color,
        level.filled,
    )
}

pub fn levels(levels: &core::LevelSet) -> design::LevelSet {
    design::LevelSet::new(levels.iter().map(level).collect()).unwrap_or_default()
}

pub fn levels_back(levels: &design::LevelSet) -> core::LevelSet {
    core::LevelSet::new(
        levels
            .iter()
            .map(|l| core::Level::new(l.severity, l.name.clone(), l.color, l.filled))
            .collect(),
    )
    .unwrap_or_default()
}

pub fn selection(selection: design::Selection) -> core::Selection {
    core::Selection {
        from: selection.from,
        to: selection.to,
    }
}

pub fn role(role: core::FieldRole) -> design::FieldRole {
    match role {
        core::FieldRole::Time => design::FieldRole::Time,
        core::FieldRole::Level => design::FieldRole::Level,
        core::FieldRole::Message => design::FieldRole::Message,
        core::FieldRole::Extra => design::FieldRole::Extra,
    }
}

pub fn role_back(role: design::FieldRole) -> core::FieldRole {
    match role {
        design::FieldRole::Time => core::FieldRole::Time,
        design::FieldRole::Level => core::FieldRole::Level,
        design::FieldRole::Message => core::FieldRole::Message,
        design::FieldRole::Extra => core::FieldRole::Extra,
    }
}

pub fn history(history: &core::QueryHistory) -> design::QueryHistory {
    let queries = |list: &[core::SavedQuery]| {
        list.iter()
            .map(|q| design::SavedQuery {
                text: q.text.clone(),
                match_case: q.match_case,
                regex: q.regex,
            })
            .collect()
    };
    design::QueryHistory {
        saved: queries(&history.saved),
        recent: queries(&history.recent),
    }
}

pub fn history_back(history: &design::QueryHistory) -> core::QueryHistory {
    let queries = |list: &[design::SavedQuery]| {
        list.iter()
            .map(|q| core::SavedQuery {
                text: q.text.clone(),
                match_case: q.match_case,
                regex: q.regex,
            })
            .collect()
    };
    core::QueryHistory {
        saved: queries(&history.saved),
        recent: queries(&history.recent),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_keys_sort_like_line_ids() {
        let id = |at, source, file, offset| core::LineId {
            at,
            source: core::SourceId(source),
            file,
            offset,
        };
        let mut ids = [
            id(-5, 9, 10_000, 900),
            id(10, 1, 9_999, 800),
            id(10, 1, 10_000, 0),
            id(10, 1, 10_000, 1 << 40),
            id(10, 70_000, 0, 0),
            id(1_800_000_000_000, 1, 0, 0),
        ];
        ids.sort();
        let keys: Vec<_> = ids.iter().map(|id| line_key(*id)).collect();
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(keys.iter().zip(ids).all(|(key, id)| key_line(*key) == id));
    }
}
