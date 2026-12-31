use std::collections::HashMap;

use pulse_core::{Location, Millis, Problem, ProblemKind, ProjectId, Source, SourceId, Status};
use pulse_design::LinkState;

pub fn known<'a>(
    sources: &[Source],
    status: &'a HashMap<SourceId, Status>,
    location: &Location,
) -> Vec<(SourceId, &'a Status)> {
    sources
        .iter()
        .filter(|source| source.location == *location)
        .filter_map(|source| Some((source.id, status.get(&source.id)?)))
        .collect()
}

pub fn connected_at(sources: &[Source], location: &Location) -> Option<Millis> {
    sources
        .iter()
        .filter(|source| source.location == *location)
        .filter_map(|source| source.connected)
        .max()
}

pub fn keep(
    status: &mut HashMap<SourceId, Status>,
    sources: &[Source],
    project: ProjectId,
    view: Option<&[SourceId]>,
) {
    status.retain(|held, _| {
        sources.iter().any(|source| {
            source.id == *held
                && source.project == project
                && view.is_none_or(|view| view.contains(held))
        })
    });
}

fn is_connection(problem: &Problem) -> bool {
    matches!(
        problem.kind,
        ProblemKind::Unreachable
            | ProblemKind::ConnectionLost
            | ProblemKind::SignInRefused
            | ProblemKind::ServerKeyChanged
    )
}

pub fn is_down(status: &Status) -> bool {
    match status {
        Status::Disconnected | Status::Retrying { .. } => true,
        Status::Failed(problem) => is_connection(problem),
        _ => false,
    }
}

pub fn state(location: &Location, logs: &[Option<&Status>]) -> LinkState {
    if *location == Location::ThisComputer {
        return LinkState::Connected;
    }
    let mut known = logs.iter().flatten();
    if known.clone().any(|status| is_down(status)) {
        LinkState::Disconnected
    } else if known.next().is_some() {
        LinkState::Connected
    } else {
        LinkState::Waiting
    }
}

pub fn describe(location: &Location, logs: &[Option<&Status>]) -> Option<String> {
    let known = || logs.iter().flatten();
    if let Some(problem) = known().find_map(|status| match status {
        Status::Failed(problem) if is_connection(problem) => Some(problem),
        _ => None,
    }) {
        return Some(problem.what.clone());
    }
    let any = |test: fn(&Status) -> bool| known().any(|status| test(status));
    let text = if any(|s| matches!(s, Status::Retrying { .. })) {
        "Connection lost"
    } else if any(|s| *s == Status::Disconnected) {
        "Disconnected"
    } else if any(|s| *s == Status::Following) {
        match location {
            Location::Cloud(_) => "Watching for new lines",
            _ => "Streaming over SSH",
        }
    } else if any(|s| *s == Status::Loading) {
        "Connecting"
    } else if any(|s| *s == Status::Stopped) {
        "Loaded, not following"
    } else {
        known().next()?;
        "Connected"
    };
    Some(text.into())
}

#[cfg(test)]
mod tests {
    use pulse_core::{Change, Load, UNMAPPED, Workspace};

    use super::*;

    fn same_server_in_two_projects() -> (Workspace, Location) {
        let mut workspace = Workspace::default();
        workspace.settle();
        workspace
            .apply(Change::CreateProject("Launch".into()))
            .unwrap();
        let launch = workspace.projects[0].id;
        let web = Location::Server("web".into());
        for (project, name) in [(UNMAPPED, "app.log"), (launch, "test.log")] {
            workspace
                .add_source(project, web.clone(), "/l", name, Load::Everything)
                .unwrap();
        }
        (workspace, web)
    }

    #[test]
    fn a_server_has_one_state_in_every_project() {
        let (mut workspace, web) = same_server_in_two_projects();
        let open = workspace.sources[0].id;
        workspace.sources[0].connected = Some(7);
        let status = HashMap::from([(open, Status::Disconnected)]);
        let held = known(&workspace.sources, &status, &web);
        assert_eq!(held, [(open, &Status::Disconnected)]);
        let statuses: Vec<_> = held.iter().map(|(_, status)| Some(*status)).collect();
        assert_eq!(state(&web, &statuses), LinkState::Disconnected);
        assert_eq!(connected_at(&workspace.sources, &web), Some(7));
        let other = Location::Server("db".into());
        assert!(known(&workspace.sources, &status, &other).is_empty());
    }

    #[test]
    fn only_logs_still_in_the_session_keep_a_status() {
        let (workspace, _) = same_server_in_two_projects();
        let ids: Vec<_> = workspace.sources.iter().map(|source| source.id).collect();
        let both: HashMap<_, _> = ids.iter().map(|id| (*id, Status::Following)).collect();
        let mut status = both.clone();
        keep(&mut status, &workspace.sources, UNMAPPED, None);
        assert_eq!(status.keys().collect::<Vec<_>>(), [&ids[0]]);
        let mut status = both;
        keep(&mut status, &workspace.sources, UNMAPPED, Some(&ids[1..]));
        assert!(status.is_empty());
    }

    #[test]
    fn one_lost_log_takes_the_whole_source_down() {
        let server = Location::Server("web".into());
        let (up, off) = (Status::Following, Status::Disconnected);
        let lost = Status::Retrying { at: 5 };
        assert_eq!(state(&server, &[None, None]), LinkState::Waiting);
        assert_eq!(state(&server, &[Some(&up), None]), LinkState::Connected);
        for down in [&off, &lost] {
            let logs = [Some(&up), Some(down)];
            assert_eq!(state(&server, &logs), LinkState::Disconnected);
        }
        assert_eq!(
            describe(&server, &[Some(&up), Some(&off)]).as_deref(),
            Some("Disconnected")
        );
        assert_eq!(describe(&server, &[None]), None);
        let bucket = Location::Cloud("s3://logs".into());
        assert_eq!(
            describe(&bucket, &[Some(&up)]).as_deref(),
            Some("Watching for new lines")
        );
    }

    #[test]
    fn a_file_problem_stays_with_its_log() {
        let server = Location::Server("web".into());
        let failed = |kind| Status::Failed(Problem::new(kind, "What", "Next"));
        let (up, closed) = (Status::Following, failed(ProblemKind::NotAllowed));
        let logs = [Some(&up), Some(&closed)];
        assert_eq!(state(&server, &logs), LinkState::Connected);
        assert_eq!(
            describe(&server, &logs).as_deref(),
            Some("Streaming over SSH")
        );
        let refused = failed(ProblemKind::SignInRefused);
        assert_eq!(state(&server, &[Some(&refused)]), LinkState::Disconnected);
        assert_eq!(
            describe(&server, &[Some(&refused)]).as_deref(),
            Some("What")
        );
    }
}
