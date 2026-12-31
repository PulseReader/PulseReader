use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, Focusable, Pixels, ScrollHandle, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use pulse_core::{
    Change, Counts, EVERY_FILE, FileId, Filter, LineId, Location, MIXED_FORMATS, Overview, Row,
    SourceId, Status, UNMAPPED, about_message, phrase, unpacked_name,
};
use pulse_design::*;
use pulse_engine::{Command, Goto, Update};

use crate::{
    Go, Screen, convert, link,
    model::{Model, ModelEvent},
    prefs,
    ui::{now, page, refusal, short_path, sources_and_logs, stack, theme_button},
};

struct Trouble {
    server: Option<Location>,
    logs: Vec<SourceId>,
    title: String,
    detail: String,
    retry: &'static str,
    off: bool,
}

struct Around {
    around: Surroundings,
    anchor: LineId,
    origin: Option<LineId>,
    back: Selection,
}

pub struct Viewer {
    model: Entity<Model>,
    number: u64,
    rows: Vec<Row>,
    lines: Vec<LogRow>,
    names: HashMap<FileId, SharedString>,
    fields: HashSet<Arc<str>>,
    search: Entity<SearchBar>,
    range: Entity<TimeRange>,
    zone: Entity<ZoneSwitch>,
    timeline: Entity<Timeline>,
    page: ScrollHandle,
    table: Entity<LogTable>,
    selection: Selection,
    hidden_files: HashSet<FileId>,
    hidden_levels: HashSet<String>,
    only_unfit: bool,
    counts: Vec<(Level, usize)>,
    other: usize,
    shown: usize,
    start: usize,
    length: usize,
    drawn: u64,
    scrolling: bool,
    picked: Option<LineId>,
    paused_at: Option<i64>,
    reveal: Option<LineId>,
    around: Option<Around>,
    searched: bool,
    side_width: Pixels,
    side_open: bool,
    detail_width: Pixels,
    _subscriptions: Vec<Subscription>,
    _clock: Task<()>,
}

impl EventEmitter<Go> for Viewer {}

fn file_key(file: FileId) -> SharedString {
    format!("{}:{}", file.source.0, file.file).into()
}

fn file_of(key: &str) -> Option<FileId> {
    let (source, file) = key.split_once(':')?;
    Some(FileId {
        source: SourceId(source.parse().ok()?),
        file: file.parse().ok()?,
    })
}

fn gets_new_lines(
    overview: &Overview,
    status: &HashMap<SourceId, Status>,
    sources: &[&pulse_core::Source],
) -> bool {
    sources.is_empty()
        || sources.iter().any(|source| {
            let packed = overview
                .sources
                .iter()
                .find(|held| held.source == source.id)
                .and_then(|held| held.files.last())
                .is_some_and(|file| unpacked_name(&file.name) != file.name);
            !packed && status.get(&source.id) != Some(&Status::Stopped)
        })
}

fn total_lines(overview: &Overview) -> usize {
    overview
        .sources
        .iter()
        .flat_map(|source| &source.files)
        .map(|file| file.lines)
        .sum()
}

fn lane_label(name: &str, whole: bool) -> &str {
    if whole {
        name.rsplit_once('/').map_or(name, |(_, last)| last)
    } else {
        file_label(name)
    }
}

impl Viewer {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let layout = prefs::layout(cx);
        let clock = if layout.utc == Some(true) {
            Clock::UTC
        } else {
            Clock::LOCAL
        };
        let at = now();
        let range = cx.new(|cx| TimeRange::new(at - DAY, at, clock, window, cx));
        let zone = cx.new(|_| ZoneSwitch::new(clock, at));
        let search = cx.new(|cx| {
            SearchBar::new(window, cx)
                .leading(range.clone())
                .leading(zone.clone())
        });
        let timeline = cx.new(|_| Timeline::new(clock));
        if let Some(open) = layout.timeline_open {
            timeline.update(cx, |timeline, cx| timeline.set_open(open, cx));
        }
        let table = cx.new(|cx| LogTable::new(clock, cx));
        if let Some([time, level, source, message]) = layout.columns {
            let columns = LogColumns {
                time: px(time),
                level: px(level),
                source: px(source),
                message: px(message),
            };
            table.update(cx, |table, cx| table.set_columns(Some(columns), cx));
        }
        let subscriptions = vec![
            cx.subscribe(&search, |this, search, event, cx| match event {
                SearchBarEvent::Changed => this.filters_changed(cx),
                SearchBarEvent::Next => this.step(true, cx),
                SearchBarEvent::Previous => this.step(false, cx),
                SearchBarEvent::HistoryChanged => {
                    let history = convert::history_back(search.read(cx).history());
                    this.model.update(cx, |model, cx| {
                        model.change(Change::SetHistory(history), cx)
                    });
                }
            }),
            cx.subscribe(&range, |this, _, TimeRangeEvent::Changed(selection), cx| {
                let selection = *selection;
                this.around = None;
                this.timeline
                    .update(cx, |timeline, cx| timeline.set_selection(selection, cx));
                this.selection = selection;
                this.refilter(cx);
            }),
            cx.subscribe(
                &timeline,
                |this, _, event: &TimelineEvent, cx| match *event {
                    TimelineEvent::Changed(selection) => {
                        this.around = None;
                        this.range
                            .update(cx, |range, cx| range.set_selection(selection, cx));
                        this.selection = selection;
                        this.refilter(cx);
                    }
                    TimelineEvent::Folded(open) => {
                        prefs::keep(cx, |layout| layout.timeline_open = Some(open));
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(&zone, |this, _, ZoneSwitchEvent::Changed(clock), cx| {
                let utc = *clock == Clock::UTC;
                prefs::keep(cx, |layout| layout.utc = Some(utc));
                this.set_clock(*clock, cx)
            }),
            cx.subscribe(&table, |this, table, event, cx| {
                match event {
                    LogTableEvent::ColumnsResized => {
                        let columns = table.read(cx).columns().map(|columns| {
                            [columns.time, columns.level, columns.source, columns.message]
                                .map(f32::from)
                        });
                        prefs::keep(cx, |layout| layout.columns = columns);
                    }
                    LogTableEvent::FollowStopped => {
                        this.paused_at = Some(this.model.read(cx).overview.arrived);
                    }
                    LogTableEvent::Selected(key) => this.picked = this.line_id(*key),
                    LogTableEvent::CopyRequested => this.copy_lines(cx),
                    LogTableEvent::ReachedTop if this.start == 0 => this.load_earlier(cx),
                    LogTableEvent::Needs(row) => this.scroll(Goto::Row(*row), cx),
                    _ => {}
                }
                cx.notify();
            }),
            cx.subscribe(&model, |this, _, event, cx| this.on_model(event, cx)),
            cx.observe(&model, |this, model, cx| {
                let history = convert::history(&model.read(cx).workspace.history);
                if *this.search.read(cx).history() != history {
                    this.search
                        .update(cx, |search, cx| search.set_history(history, cx));
                }
                cx.notify();
            }),
            cx.observe_global::<LevelSet>(|this, cx| this.refilter(cx)),
        ];
        let ticking = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let ticked = this.update(cx, |this, cx| {
                    let retrying = this
                        .model
                        .read(cx)
                        .status
                        .values()
                        .any(|status| matches!(status, Status::Retrying { .. }));
                    if retrying {
                        cx.notify();
                    }
                });
                if ticked.is_err() {
                    break;
                }
            }
        });
        Self {
            model,
            number: 0,
            rows: Vec::new(),
            lines: Vec::new(),
            names: HashMap::new(),
            fields: HashSet::new(),
            search,
            range,
            zone,
            timeline,
            page: ScrollHandle::new(),
            table,
            selection: Selection::everything(at - DAY),
            hidden_files: HashSet::new(),
            hidden_levels: HashSet::new(),
            only_unfit: false,
            counts: Vec::new(),
            other: 0,
            shown: 0,
            start: 0,
            length: 0,
            drawn: 0,
            scrolling: false,
            picked: None,
            paused_at: None,
            reveal: None,
            around: None,
            searched: false,
            side_width: px(layout.side_width.unwrap_or(252.)),
            side_open: layout.side_open.unwrap_or(true),
            detail_width: px(layout.detail_width.unwrap_or(320.)),
            _subscriptions: subscriptions,
            _clock: ticking,
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.start_search(window, cx));
    }

    fn copy_lines(&mut self, cx: &mut Context<Self>) {
        let picked = self.table.read(cx).picked();
        let model = self.model.read(cx);
        if let Some(session) = model.session {
            model.send(Command::Copy {
                session,
                spans: picked
                    .spans
                    .into_iter()
                    .map(|(from, to)| (convert::key_line(from), convert::key_line(to)))
                    .collect(),
                left_out: picked.left_out.into_iter().map(convert::key_line).collect(),
            });
        }
    }

    fn on_model(&mut self, event: &ModelEvent, cx: &mut Context<Self>) {
        match event {
            ModelEvent::Copied { lines, total } => self
                .table
                .update(cx, |table, cx| table.show_copied(*lines, *total, cx)),
            ModelEvent::Opening => self.reset(cx),
            ModelEvent::Opened => self.refilter(cx),
            ModelEvent::Arrived(update) => match update.as_ref() {
                Update::Rows {
                    view,
                    trimmed,
                    from,
                    rows,
                    start,
                    length,
                    total,
                    counts,
                    ..
                } if self.expects(*view) => {
                    self.drawn = *view;
                    (self.start, self.length, self.shown) = (*start, *length, *total);
                    self.take_rows(*trimmed, *from, rows, cx);
                    self.take_counts(counts, cx);
                }
                Update::Earlier {
                    view,
                    trimmed,
                    rows,
                    start,
                    length,
                    total,
                    counts,
                    ..
                } if self.expects(*view) => {
                    self.drawn = *view;
                    (self.start, self.length, self.shown) = (*start, *length, *total);
                    self.take_earlier(*trimmed, rows, cx);
                    self.take_counts(counts, cx);
                }
                Update::LoadingEarlier { loading, .. } => {
                    self.table
                        .update(cx, |table, cx| table.set_loading_earlier(*loading, cx));
                }
                Update::Hit { view, line, .. } if *view == self.number => {
                    let key = convert::line_key(*line);
                    self.table.update(cx, |table, cx| table.reveal(key, cx));
                }
                Update::Overview { overview, .. } => self.take_overview(overview, cx),
                _ => {}
            },
        }
    }

    fn expects(&self, view: u64) -> bool {
        view == self.number || (self.scrolling && view == self.drawn)
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        self.lines.clear();
        self.names.clear();
        self.fields.clear();
        self.hidden_files.clear();
        self.hidden_levels.clear();
        self.only_unfit = false;
        self.counts.clear();
        self.other = 0;
        self.shown = 0;
        self.start = 0;
        self.length = 0;
        self.drawn = 0;
        self.scrolling = false;
        self.picked = None;
        self.paused_at = None;
        self.reveal = None;
        self.around = None;
        self.searched = false;
        self.selection = Selection::everything(0);
        let selection = self.selection;
        self.range
            .update(cx, |range, cx| range.set_selection(selection, cx));
        self.timeline.update(cx, |timeline, cx| {
            timeline.set_lanes(Vec::new(), cx);
            timeline.set_selection(selection, cx);
        });
        self.table.update(cx, |table, cx| {
            table.deselect(cx);
            table.set_rows(Vec::new(), cx);
            table.set_following(true, cx);
        });
        let filters = match self.model.read(cx).shown().0.as_slice() {
            [only] => only.filters.join(" "),
            _ => String::new(),
        };
        self.search.update(cx, |search, cx| {
            search.set_matches(MatchCount::None, cx);
            search.set_text(filters, cx);
        });
        cx.notify();
    }

    fn filter(&self, cx: &Context<Self>) -> Filter {
        let options = self.search.read(cx).options();
        let start = self.model.read(cx).overview.span.map(|span| span.0);
        let from = if start.is_none_or(|start| self.selection.from <= start) {
            i64::MIN
        } else {
            self.selection.from
        };
        let range = convert::selection(Selection {
            from,
            to: self.selection.to,
        });
        if self.around.is_some() {
            return Filter {
                text: String::new(),
                match_case: false,
                regex: false,
                only_matches: false,
                only_unfit: false,
                range,
                hidden_files: HashSet::new(),
                hidden_levels: HashSet::new(),
            };
        }
        Filter {
            text: options.text.to_string(),
            match_case: options.match_case,
            regex: options.regex,
            only_matches: options.only_matches,
            only_unfit: self.only_unfit,
            range,
            hidden_files: self.hidden_files.clone(),
            hidden_levels: self.hidden_levels.clone(),
        }
    }

    fn highlight(&mut self, cx: &mut Context<Self>) {
        let options = self.search.read(cx).options().clone();
        let fields = &self.fields;
        let query = parse_query(&options.text, |name| {
            name == "level" || about_message(name) || fields.contains(name)
        });
        let filters_only = query.text.is_empty();
        self.search.update(cx, |search, cx| {
            search.set_filters_only(filters_only, cx);
        });
        let needle = if options.regex {
            query.text
        } else if query.text.is_empty() {
            query
                .terms
                .into_iter()
                .find(|term| term.op == Op::Is && about_message(&term.field))
                .map(|term| term.value)
                .unwrap_or_default()
        } else {
            phrase(&query.text).into_owned()
        };
        let pattern = (options.regex && !needle.is_empty())
            .then(|| {
                regex::RegexBuilder::new(&needle)
                    .case_insensitive(!options.match_case)
                    .build()
                    .ok()
            })
            .flatten();
        let highlighter = (!needle.is_empty()).then(|| {
            Rc::new(move |text: &str| match &pattern {
                Some(pattern) => pattern
                    .find_iter(text)
                    .map(|found| found.range())
                    .filter(|r| !r.is_empty())
                    .collect(),
                None if options.regex => Vec::new(),
                None => find_all(text, &needle, options.match_case),
            }) as Rc<dyn Fn(&str) -> Vec<std::ops::Range<usize>>>
        });
        self.table
            .update(cx, |table, cx| table.set_highlighter(highlighter, cx));
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.highlight(cx);
        if let Some(session) = self.model.read(cx).session {
            let table = self.table.read(cx);
            let kept = (!table.is_following())
                .then(|| table.top_line())
                .flatten()
                .and_then(|key| self.line_id(key));
            if let Some(line) = kept {
                self.model.read(cx).send(Command::Scroll {
                    session,
                    view: self.drawn,
                    to: Goto::Line(line),
                });
            }
            self.number += 1;
            let filter = self.filter(cx);
            self.model.read(cx).send(Command::Show {
                session,
                view: self.number,
                filter,
            });
        }
        cx.notify();
    }

    fn log_row(&mut self, row: &Row, cx: &Context<Self>) -> LogRow {
        match row {
            Row::Line { line, .. } => {
                for (name, _) in &line.fields {
                    if !self.fields.contains(name) {
                        self.fields.insert(name.clone());
                    }
                }
                let held = self.model.read(cx);
                let source: SharedString = held
                    .workspace
                    .source(line.id.source)
                    .map(|source| held.label(source).into())
                    .unwrap_or_default();
                let file = self
                    .names
                    .get(&line.id.file_id())
                    .cloned()
                    .unwrap_or_else(|| source.clone());
                LogRow::Line(convert::line(line, source, file))
            }
            Row::Marker { text, .. } => LogRow::Marker(SharedString::from(text.clone())),
        }
    }

    fn take_counts(&mut self, counts: &Counts, cx: &mut Context<Self>) {
        self.counts = counts
            .levels
            .iter()
            .map(|(level, count)| (convert::level(level), *count))
            .collect();
        self.other = counts.other;
        let matched = match counts.matches {
            pulse_core::MatchCount::None => MatchCount::None,
            pulse_core::MatchCount::Found(n) => MatchCount::Found(n),
            pulse_core::MatchCount::InvalidPattern => MatchCount::InvalidPattern,
        };
        self.search
            .update(cx, |search, cx| search.set_matches(matched, cx));
    }

    fn line_id(&self, key: u128) -> Option<LineId> {
        self.rows.iter().find_map(|row| match row {
            Row::Line { line, .. } if convert::line_key(line.id) == key => Some(line.id),
            _ => None,
        })
    }

    fn scroll(&mut self, to: Goto, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if let Some(session) = model.session
            && !self.scrolling
        {
            model.send(Command::Scroll {
                session,
                view: self.drawn,
                to,
            });
            self.scrolling = true;
        }
    }

    fn take_rows(&mut self, trimmed: usize, from: usize, rows: &[Row], cx: &mut Context<Self>) {
        let first = !self.searched;
        self.searched = true;
        let trimmed = trimmed.min(self.rows.len());
        let kept = self.rows.len() - trimmed;
        self.scrolling = false;
        let (start, length) = (self.start, self.length);
        if trimmed == 0 && from >= kept && rows.is_empty() && !first {
            self.table
                .update(cx, |table, cx| table.set_extent(start, length, cx));
            cx.notify();
            return;
        }
        let from = from.min(kept);
        let tail: Vec<_> = rows.iter().map(|row| self.log_row(row, cx)).collect();
        self.rows.drain(..trimmed);
        self.rows.truncate(from);
        self.rows.extend_from_slice(rows);
        self.lines.drain(..trimmed);
        self.lines.truncate(from);
        self.lines.extend(tail);
        let all = self.lines.clone();
        self.highlight(cx);
        self.table.update(cx, |table, cx| {
            table.show(start, length, all, cx);
            if first && table.is_following() {
                table.set_following(true, cx);
            }
        });
        if let Some(line) = self.reveal.take() {
            let key = convert::line_key(line);
            if self.line_id(key).is_some() {
                self.table.update(cx, |table, cx| table.reveal(key, cx));
            } else {
                self.scroll(Goto::Line(line), cx);
                self.reveal = Some(line);
            }
        }
        cx.notify();
    }

    fn take_earlier(&mut self, trimmed: usize, rows: &[Row], cx: &mut Context<Self>) {
        self.scrolling = false;
        let older: Vec<_> = rows.iter().map(|row| self.log_row(row, cx)).collect();
        let keep = self.rows.len().saturating_sub(trimmed);
        self.rows.truncate(keep);
        self.lines.truncate(keep);
        self.rows.splice(0..0, rows.iter().cloned());
        self.lines.splice(0..0, older);
        let (start, length, all) = (self.start, self.length, self.lines.clone());
        self.table
            .update(cx, |table, cx| table.show(start, length, all, cx));
        cx.notify();
    }

    fn take_overview(&mut self, overview: &Arc<Overview>, cx: &mut Context<Self>) {
        let mut renamed = false;
        for source in &overview.sources {
            for file in &source.files {
                let name = SharedString::from(file.name.clone());
                if self.names.get(&file.file) != Some(&name) {
                    self.names.insert(file.file, name);
                    renamed = true;
                }
            }
        }
        if renamed && !self.rows.is_empty() {
            let rows = std::mem::take(&mut self.rows);
            self.lines = rows.iter().map(|row| self.log_row(row, cx)).collect();
            self.rows = rows;
            let (start, length, lines) = (self.start, self.length, self.lines.clone());
            self.table
                .update(cx, |table, cx| table.show(start, length, lines, cx));
        }
        if let Some((start, end)) = overview.span {
            self.range.update(cx, |range, _| range.set_span(start, end));
            self.zone.update(cx, |zone, cx| zone.set_now(end, cx));
        }
        self.refresh_timeline(cx);
        cx.notify();
    }

    fn refresh_timeline(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let overview = model.overview.clone();
        let Some((start, last)) = overview.span else {
            return;
        };
        let bin = overview.bin.max(1);
        let lanes = model
            .shown()
            .0
            .into_iter()
            .filter_map(|source| {
                let held = overview
                    .sources
                    .iter()
                    .find(|held| held.source == source.id)?;
                let mut files: Vec<_> = held.files.iter().filter(|f| f.lines > 0).collect();
                files.sort_by_key(|file| file.file.file);
                let whole = source.name == EVERY_FILE;
                Some(TimelineLane {
                    name: model.label(source).into(),
                    files: files
                        .into_iter()
                        .map(|file| {
                            let first = ((file.start - start) / bin).max(0) as usize;
                            let after = (((file.end - start) / bin) as usize + 1)
                                .min(file.bins.len())
                                .max(first);
                            let at = |ix: usize| (start + ix as Millis * bin).min(last + 1);
                            TimelineFile {
                                label: lane_label(&file.name, whole).to_string().into(),
                                start: at(first),
                                end: at(after),
                                bins: file.bins.get(first..after).map_or_else(Vec::new, |bins| {
                                    bins.iter()
                                        .map(|b| Bin {
                                            total: b.total,
                                            errors: b.errors,
                                        })
                                        .collect()
                                }),
                                enabled: !self.hidden_files.contains(&file.file),
                            }
                        })
                        .collect(),
                })
            })
            .collect();
        let selection = self.selection;
        self.timeline.update(cx, |timeline, cx| {
            timeline.set_lanes(lanes, cx);
            timeline.set_selection(selection, cx);
        });
    }

    fn select_range(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.selection = selection;
        self.range
            .update(cx, |range, cx| range.set_selection(selection, cx));
        self.timeline
            .update(cx, |timeline, cx| timeline.set_selection(selection, cx));
    }

    fn show_around(&mut self, line: &LogLine, cx: &mut Context<Self>) {
        let shown = self.line_id(line.id);
        let Some(anchor) = shown.or(self.picked) else {
            return;
        };
        let around = Surroundings::new(line.at);
        self.picked = Some(anchor);
        match &mut self.around {
            Some(held) => held.anchor = anchor,
            None => {
                self.around = Some(Around {
                    around,
                    anchor,
                    origin: shown,
                    back: self.selection,
                })
            }
        }
        self.resize_around(around, cx);
    }

    fn resize_around(&mut self, around: Surroundings, cx: &mut Context<Self>) {
        let Some(held) = &mut self.around else {
            return;
        };
        held.around = around;
        let table = self.table.read(cx);
        self.reveal = table
            .selected()
            .filter(|line| around.selection().contains(line.at))
            .and(self.picked)
            .or(Some(held.anchor));
        self.select_range(around.selection(), cx);
        self.refilter(cx);
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(held) = self.around.take() {
            self.reveal = held.origin;
            self.select_range(held.back, cx);
            self.refilter(cx);
        }
    }

    fn filters_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(held) = self.around.take() {
            self.reveal = None;
            self.select_range(held.back, cx);
        }
        self.refilter(cx);
    }

    fn set_clock(&mut self, clock: Clock, cx: &mut Context<Self>) {
        self.range
            .update(cx, |range, cx| range.set_clock(clock, cx));
        self.timeline
            .update(cx, |timeline, cx| timeline.set_clock(clock, cx));
        self.table
            .update(cx, |table, cx| table.set_clock(clock, cx));
        cx.notify();
    }

    fn load_earlier(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if let Some(session) = model.session
            && model.ready
            && model.overview.has_earlier
        {
            model.send(Command::LoadEarlier(session));
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if let Some(session) = model.session {
            model.send(Command::FindHit {
                session,
                view: self.number,
                from: self.picked,
                forward,
            });
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.around = None;
        self.hidden_files.clear();
        self.hidden_levels.clear();
        self.only_unfit = false;
        self.select_range(Selection::everything(0), cx);
        self.search.update(cx, |search, cx| search.set_text("", cx));
        self.refresh_timeline(cx);
        self.refilter(cx);
    }

    fn places(&self, cx: &Context<Self>) -> Vec<Place> {
        let model = self.model.read(cx);
        let mut places: Vec<Place> = Vec::new();
        for held in model.shown().0 {
            let overview = model.overview.sources.iter().find(|s| s.source == held.id);
            let mut files: Vec<_> = overview.map_or_else(Vec::new, |s| s.files.iter().collect());
            files.sort_by_key(|file| std::cmp::Reverse(file.file.file));
            let format = overview
                .and_then(|s| s.format.clone())
                .or_else(|| held.format.clone())
                .unwrap_or_else(|| "Plain text".into());
            let source = Source {
                id: held.id.0.to_string().into(),
                name: model.label(held).into(),
                format: format.into(),
                files: files
                    .into_iter()
                    .map(|file| SourceFile {
                        id: file_key(file.file),
                        name: file.name.clone().into(),
                        lines: file.lines,
                        on: !self.hidden_files.contains(&file.file),
                    })
                    .collect(),
            };
            let mut down = false;
            let (name, status): (SharedString, SharedString) = match &held.location {
                Location::ThisComputer => (
                    "This computer".into(),
                    short_path(std::path::Path::new(&held.folder)).into(),
                ),
                Location::Server(name) | Location::Cloud(name) => {
                    let logs: Vec<_> = model
                        .shown()
                        .0
                        .into_iter()
                        .filter(|log| log.location == held.location)
                        .map(|log| model.status.get(&log.id))
                        .collect();
                    down = link::state(&held.location, &logs).is_down();
                    let status = link::describe(&held.location, &logs)
                        .unwrap_or_else(|| "Connecting".into());
                    (name.clone().into(), status.into())
                }
            };
            match places.iter_mut().find(|p| p.name == name) {
                Some(place) => place.sources.push(source),
                None => places.push(Place {
                    name,
                    status,
                    down,
                    sources: vec![source],
                }),
            }
        }
        places
    }

    fn banners(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let model = self.model.read(cx);
        let Some(session) = model.session else {
            return Vec::new();
        };
        let mut troubles: Vec<Trouble> = Vec::new();
        for log in model.shown().0 {
            let Some(status) = model.status.get(&log.id) else {
                continue;
            };
            let server = match &log.location {
                Location::ThisComputer => None,
                remote => link::is_down(status).then(|| remote.clone()),
            };
            if let Some(held) = troubles
                .iter_mut()
                .find(|held| server.is_some() && held.server == server)
            {
                held.logs.push(log.id);
                held.off &= *status == Status::Disconnected;
                continue;
            }
            let at = match &server {
                Some(Location::Server(name) | Location::Cloud(name)) => name.clone(),
                _ => model.label(log),
            };
            let (title, detail, retry) = match status {
                Status::Disconnected => (
                    format!("Disconnected from {at}."),
                    "Lines already loaded are still here.".into(),
                    "Connect",
                ),
                Status::Retrying { at: next } => {
                    let seconds = ((next - now()).max(0) + SECOND - 1) / SECOND;
                    (
                        format!("Lost connection to {at}."),
                        format!("Trying again in {}.", count(seconds as usize, "second")),
                        "Try now",
                    )
                }
                Status::Failed(problem) => {
                    (problem.what.clone(), problem.next.clone(), "Try again")
                }
                _ => continue,
            };
            troubles.push(Trouble {
                server,
                logs: vec![log.id],
                title,
                detail,
                retry,
                off: *status == Status::Disconnected,
            });
        }
        troubles
            .into_iter()
            .map(|trouble| {
                let key = trouble.logs[0].0 as usize;
                let (again, stop) = (trouble.logs.clone(), trouble.logs);
                let held = trouble
                    .server
                    .as_ref()
                    .is_some_and(|location| self.model.read(cx).held.contains(location));
                Banner::new(trouble.title)
                    .detail(trouble.detail)
                    .child(
                        Button::new(("retry", key), trouble.retry)
                            .disabled(held)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                for source in again.iter().copied() {
                                    this.model
                                        .read(cx)
                                        .send(Command::TryNow { session, source });
                                }
                            })),
                    )
                    .when(!trouble.off, |banner| {
                        banner.child(
                            Button::new(("stop", key), "Stop following")
                                .quiet()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    for source in stop.iter().copied() {
                                        this.model.read(cx).send(Command::Follow {
                                            session,
                                            source,
                                            on: false,
                                        });
                                    }
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    fn misfits(&self, cx: &mut Context<Self>) -> Option<Footnote> {
        let told: Vec<_> = self
            .model
            .read(cx)
            .overview
            .sources
            .iter()
            .filter(|source| source.misfits > 0)
            .filter_map(|source| Some((source.misfits, source.format.clone()?)))
            .collect();
        let lines: usize = told.iter().map(|(lines, _)| lines).sum();
        let filtered = self.only_unfit && self.around.is_none();
        if lines == 0 && !filtered {
            return None;
        }
        let same = told.windows(2).all(|pair| pair[0].1 == pair[1].1);
        let format = match told.first() {
            Some((_, format)) if same && format != MIXED_FORMATS => format.as_str(),
            Some(_) if same => "any known format",
            _ => "their format",
        };
        let text = if filtered {
            format!("Showing only the lines that don’t fit {format}.")
        } else if lines == 1 {
            format!("1 line doesn’t fit {format}. It’s kept as plain text with the line above.")
        } else {
            format!(
                "{lines} lines don’t fit {format}. They’re kept as plain text with the line above."
            )
        };
        let show = match (filtered, lines) {
            (true, _) => "Show all lines",
            (false, 1) => "Show this line",
            (false, _) => "Show these lines",
        };
        Some(
            Footnote::new(text)
                .child(
                    Button::new("unfit", show).on_click(cx.listener(move |this, _, _, cx| {
                        this.only_unfit = !filtered;
                        this.filters_changed(cx);
                    })),
                )
                .child(
                    Button::new("format", "Change format")
                        .link()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Go(Screen::Settings)))),
                ),
        )
    }

    fn follow(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            self.paused_at = None;
            let left = self.around.take();
            let from = left
                .as_ref()
                .map_or(self.selection.from, |held| held.back.from);
            if left.is_some() || self.selection.to.is_some() {
                self.select_range(Selection { from, to: None }, cx);
                self.refilter(cx);
            } else if self.start + self.rows.len() < self.length {
                self.scrolling = false;
                self.scroll(Goto::Latest, cx);
            }
        } else {
            self.paused_at = Some(self.model.read(cx).overview.arrived);
        }
        self.table
            .update(cx, |table, cx| table.set_following(on, cx));
        cx.notify();
    }

    fn nothing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let go =
            |screen: Screen| cx.listener(move |_, _: &gpui::ClickEvent, _, cx| cx.emit(Go(screen)));
        let model = self.model.read(cx);
        if self.shown > 0 {
            return None;
        }
        let loading = model.session.is_some() && (!model.ready || !self.searched);
        if loading {
            return Some(
                div()
                    .p(px(24.))
                    .text_color(cx.theme().muted)
                    .child("Loading")
                    .into_any_element(),
            );
        }
        let message = if model.session.is_none() {
            Message::new(
                "Open a log to start",
                "Pick a source, or add files from this computer, a server or cloud storage.",
            )
        } else if model.shown().0.is_empty() {
            Message::new(
                "Nothing to show yet",
                "This project has no logs. Add files from this computer, a server or cloud storage.",
            )
        } else if total_lines(&model.overview) == 0 {
            Message::new(
                "These logs have no lines yet",
                "New lines appear here as they’re written.",
            )
        } else {
            return Some(
                NoMatches::new(cx.listener(|this, _: &(), _, cx| this.clear(cx)))
                    .into_any_element(),
            );
        };
        Some(
            stack(0.)
                .p(px(24.))
                .max_w(px(620.))
                .child(
                    message
                        .action(
                            Button::new("open-add", "Add source")
                                .primary()
                                .size(ButtonSize::Medium)
                                .on_click(go(Screen::Connect)),
                        )
                        .action(
                            Button::new("open-home", "All sources")
                                .size(ButtonSize::Medium)
                                .on_click(go(Screen::Home)),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let window_width = window.viewport_size().width;
        let side_most = (window_width - px(820.)).max(px(252.)).min(Sidebar::MOST);
        let side_width = self.side_width.min(side_most);
        let side_taken = if self.side_open {
            side_width + Splitter::WIDTH
        } else {
            px(45.)
        };
        let overflows = self.page.max_offset().y > px(1.);
        let handle = self.page.clone();
        cx.on_next_frame(window, move |_, _, cx| {
            if (handle.max_offset().y > px(1.)) != overflows {
                cx.notify();
            }
        });
        let gutter = if overflows { Scrollbar::WIDTH } else { px(0.) };
        self.table.update(cx, |table, _| {
            table.set_full_width(window_width - side_taken - gutter)
        });
        let detail_most = window_width - side_taken - gutter - px(369.);
        let table_least = (window.viewport_size().height * 0.6).max(px(320.));
        let following = self.table.read(cx).is_following();
        let selected = self.table.read(cx).selected().cloned();
        let banners = self.banners(cx);
        let footnote = self.misfits(cx);
        let selection = self.table.update(cx, |table, cx| table.selection_bar(cx));
        let nothing = self.nothing(cx);
        let places = self.places(cx);
        let go =
            |screen: Screen| cx.listener(move |_, _: &gpui::ClickEvent, _, cx| cx.emit(Go(screen)));
        let model = self.model.read(cx);
        let project = model.current_name();
        let editable = model.current() != UNMAPPED;
        let (sources, partial) = model.shown();
        let total = total_lines(&model.overview);
        let (heading, scope) = match sources.as_slice() {
            [only] => {
                let place = match &only.location {
                    Location::ThisComputer => "This computer",
                    Location::Server(name) | Location::Cloud(name) => name,
                };
                (
                    SharedString::from(model.label(only)),
                    format!("{place}, in {project}"),
                )
            }
            all => {
                let files: usize = model.overview.sources.iter().map(|s| s.files.len()).sum();
                (
                    project.clone(),
                    format!(
                        "{}, {}",
                        sources_and_logs(all.iter().copied()),
                        count(files, "file")
                    ),
                )
            }
        };
        let fixed = model.ready && !gets_new_lines(&model.overview, &model.status, &sources);
        let following = following && !fixed;
        let missed = self
            .paused_at
            .map_or(0, |at| (model.overview.arrived - at).max(0));
        let status = match (following, missed) {
            _ if model.session.is_none() => String::new(),
            _ if !model.ready => "Loading".to_string(),
            _ if fixed => "Not following".to_string(),
            (true, _) => "Following new lines".to_string(),
            (false, 0) => "Paused".to_string(),
            (false, n) => format!("{n} new since you paused"),
        };
        let problem = model.problem.clone();

        page(cx)
            .child(
                Header::new(heading)
                    .subtitle(scope)
                    .when(partial, |this| {
                        this.tab(Button::new("whole", "Show whole project").link().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.model.update(cx, |model, cx| {
                                    let project = model.current();
                                    model.open(project, None, cx);
                                })
                            }),
                        ))
                    })
                    .leading(
                        Button::new("home", "All sources")
                            .link()
                            .underlined()
                            .on_click(go(Screen::Home)),
                    )
                    .when(editable, |this| {
                        this.child(
                            IconButton::new("settings", IconName::Settings, "Project settings")
                                .header()
                                .on_click(go(Screen::Settings)),
                        )
                    })
                    .child(theme_button(cx))
                    .child(
                        Button::new("add", "Add source")
                            .icon(IconName::Plus)
                            .primary()
                            .on_click(go(Screen::Connect)),
                    ),
            )
            .children(problem.map(|problem| {
                Banner::new(problem.what).detail(problem.next).child(
                    Button::new("dismiss", "Dismiss").on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |model, cx| model.dismiss_problem(cx))
                    })),
                )
            }))
            .children(banners)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Sidebar::new("Sources", side_width, self.side_open)
                            .most(side_most)
                            .on_open(cx.listener(|this, open: &bool, _, cx| {
                                this.side_open = *open;
                                let open = *open;
                                prefs::keep(cx, |layout| layout.side_open = Some(open));
                                cx.notify();
                            }))
                            .on_resize(cx.listener(|this, width: &Pixels, _, cx| {
                                this.side_width = *width;
                                let width = f32::from(*width);
                                prefs::keep(cx, |layout| layout.side_width = Some(width));
                                cx.notify();
                            }))
                            .child(
                                SourceTree::new(places)
                                    .on_toggle(cx.listener(|this, event: &FileToggled, _, cx| {
                                        let Some(file) = file_of(&event.file) else {
                                            return;
                                        };
                                        if event.on {
                                            this.hidden_files.remove(&file);
                                        } else {
                                            this.hidden_files.insert(file);
                                        }
                                        this.refresh_timeline(cx);
                                        this.filters_changed(cx);
                                    }))
                                    .when(editable, |this| {
                                        this.on_format(cx.listener(|_, _: &SharedString, _, cx| {
                                            cx.emit(Go(Screen::Settings))
                                        }))
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                            .child(
                                div()
                                    .id("main")
                                    .track_scroll(&self.page)
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .gap(px(10.))
                                    .px(px(14.))
                                    .py(px(12.))
                                    .child(self.search.clone())
                                    .child(
                                        LevelFilter::new(
                                            self.counts.clone(),
                                            self.other,
                                            self.hidden_levels.clone(),
                                        )
                                        .on_change(cx.listener(
                                            |this, hidden: &HashSet<String>, _, cx| {
                                                this.hidden_levels = hidden.clone();
                                                this.filters_changed(cx);
                                            },
                                        )),
                                    ),
                            )
                            .child(self.timeline.clone())
                            .children(self.around.as_ref().map(|held| {
                                SurroundingsBar::new(held.around, self.zone.read(cx).clock())
                                    .span(self.model.read(cx).overview.span)
                                    .on_change(cx.listener(|this, around: &Surroundings, _, cx| {
                                        this.resize_around(*around, cx)
                                    }))
                                    .on_back(cx.listener(|this, _: &(), _, cx| this.back(cx)))
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h(table_least)
                                    .child(div().flex_1().min_w_0().h_full().map(|this| {
                                        match nothing {
                                            Some(nothing) => this.child(nothing),
                                            None => this.child(self.table.clone()),
                                        }
                                    }))
                                    .when_some(selected, |this, line| {
                                        let (search, viewer) = (self.search.clone(), cx.entity());
                                        this.child(
                                            DetailPanel::new(line, self.zone.read(cx).clock())
                                                .width(self.detail_width)
                                                .most(detail_most)
                                                .on_resize(cx.listener(
                                                    |this, width: &Pixels, _, cx| {
                                                        this.detail_width = *width;
                                                        let width = f32::from(*width);
                                                        prefs::keep(cx, |layout| {
                                                            layout.detail_width = Some(width)
                                                        });
                                                        cx.notify();
                                                    },
                                                ))
                                                .on_close(cx.listener(
                                                    |this, _: &(), window, cx| {
                                                        let table = this.table.clone();
                                                        window.focus(&table.focus_handle(cx), cx);
                                                        table.update(cx, |table, cx| {
                                                            table.deselect(cx)
                                                        });
                                                    },
                                                ))
                                                .query(self.search.read(cx).options().text.clone())
                                                .on_filter(move |field, value, _, cx| {
                                                    search.update(cx, |search, cx| {
                                                        search.toggle_term(field, value, cx)
                                                    })
                                                })
                                                .on_show_around(move |line, _, cx| {
                                                    viewer.update(cx, |this, cx| {
                                                        this.show_around(line, cx)
                                                    })
                                                }),
                                        )
                                    }),
                            )
                            )
                                    .when(overflows, |this| {
                                        this.child(
                                            div()
                                                .relative()
                                                .flex_none()
                                                .w(Scrollbar::WIDTH)
                                                .child(Scrollbar::new(
                                                    "page-scroll",
                                                    self.page.clone(),
                                                )),
                                        )
                                    }),
                            )
                            .children(selection)
                            .children(footnote)
                            .child(
                                StatusBar::new()
                                    .trailing(format!("{} of {total} lines", self.shown))
                                    .child(
                                        Button::new(
                                            "follow",
                                            if following {
                                                "Pause"
                                            } else {
                                                "Follow new lines"
                                            },
                                        )
                                        .kind(if following || fixed {
                                            ButtonKind::Outlined
                                        } else {
                                            ButtonKind::Primary
                                        })
                                        .disabled(fixed)
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.follow(!following, cx)
                                            }),
                                        ),
                                    )
                                    .child(div().text_color(cx.theme().muted).child(status)),
                            ),
                    ),
            )
            .children(refusal(&self.model, cx))
    }
}

#[cfg(test)]
mod tests {
    use pulse_core::{FileOverview, Load, SourceOverview, Workspace};

    use super::*;

    fn overview(source: SourceId, names: &[&str]) -> Overview {
        let files = names
            .iter()
            .enumerate()
            .map(|(ix, name)| FileOverview {
                file: FileId {
                    source,
                    file: ix as u32,
                },
                name: (*name).into(),
                lines: 1,
                start: 0,
                end: 0,
                bins: Vec::new(),
            })
            .collect();
        Overview {
            span: None,
            has_earlier: false,
            arrived: 0,
            bin: 1,
            sources: vec![SourceOverview {
                source,
                format: None,
                misfits: 0,
                files,
            }],
        }
    }

    #[test]
    fn a_log_that_cannot_grow_is_not_followed() {
        let mut workspace = Workspace::default();
        workspace.settle();
        workspace
            .add_source(
                UNMAPPED,
                Location::ThisComputer,
                "/l",
                "a.log",
                Load::Everything,
            )
            .unwrap();
        let source = &workspace.sources[0];
        let plain = overview(source.id, &["a.log.1.gz", "a.log"]);
        let packed = overview(source.id, &["a.log.gz"]);
        let as_is = |status| HashMap::from([(source.id, status)]);
        let following = as_is(Status::Following);
        assert!(gets_new_lines(&plain, &following, &[source]));
        assert!(!gets_new_lines(&plain, &as_is(Status::Stopped), &[source]));
        assert!(!gets_new_lines(&packed, &following, &[source]));
    }
}
