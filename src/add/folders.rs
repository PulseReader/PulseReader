use std::collections::{BTreeMap, BTreeSet};

use gpui::{Context, SharedString};
use pulse_core::{FileInfo, FileSet, Location};
use pulse_design::{Folder, FolderTiles};

use super::Files;
use crate::model::Listing;

#[derive(Default)]
pub(super) struct Picks(BTreeMap<(String, String), Pick>);

struct Pick {
    asked: String,
    set: FileSet,
}

fn key(set: &FileSet) -> (String, String) {
    let folder = set
        .files
        .first()
        .and_then(|file| file.path.rsplit_once('/'))
        .map_or("", |(folder, _)| folder);
    (folder.into(), set.name.clone())
}

fn readable(set: &FileSet) -> impl Iterator<Item = &FileInfo> {
    set.files.iter().filter(|file| file.can_read)
}

impl Picks {
    pub(super) fn holds(&self, set: &FileSet) -> bool {
        self.0.contains_key(&key(set))
    }

    pub(super) fn put(&mut self, folder: &str, set: &FileSet, on: bool) {
        if !on {
            self.0.remove(&key(set));
        } else if readable(set).next().is_some() {
            let pick = Pick {
                asked: tidy(folder).into(),
                set: set.clone(),
            };
            self.0.insert(key(set), pick);
        }
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn take(&mut self) -> Vec<FileSet> {
        std::mem::take(&mut self.0)
            .into_values()
            .map(|pick| pick.set)
            .collect()
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn sizes(&self) -> Vec<u64> {
        self.0
            .values()
            .flat_map(|pick| readable(&pick.set))
            .map(|file| file.size)
            .collect()
    }

    pub(super) fn folders(&self) -> usize {
        let folders: BTreeSet<_> = self.0.keys().map(|(folder, _)| folder).collect();
        folders.len()
    }

    fn under(&self, folder: &str) -> usize {
        let below = inside(folder, "");
        self.0
            .values()
            .filter(|pick| pick.asked == folder || pick.asked.starts_with(&below))
            .flat_map(|pick| readable(&pick.set))
            .count()
    }
}

fn tidy(folder: &str) -> &str {
    match folder.trim_end_matches('/') {
        "" if folder.starts_with('/') => "/",
        tidied => tidied,
    }
}

fn inside(folder: &str, name: &str) -> String {
    match tidy(folder) {
        "" => name.into(),
        "/" => format!("/{name}"),
        folder => format!("{folder}/{name}"),
    }
}

pub(super) fn up_from(location: &Location, folder: &str) -> Option<String> {
    let server = matches!(location, Location::Server(_));
    match tidy(folder) {
        "" | "/" => None,
        "~" | "." if server => None,
        folder => Some(match folder.rsplit_once('/') {
            Some(("", _)) => "/".into(),
            Some((above, _)) => above.into(),
            None if server => "~".into(),
            None => String::new(),
        }),
    }
}

impl Files {
    pub(super) fn open_folder(
        &mut self,
        location: Location,
        folder: String,
        cx: &mut Context<Self>,
    ) {
        self.model
            .update(cx, |model, cx| model.step(location, folder, cx));
    }

    pub(super) fn folder_tiles(
        &self,
        location: &Location,
        listing: &Listing,
        cx: &Context<Self>,
    ) -> Option<FolderTiles> {
        if listing.folders.is_empty() {
            return None;
        }
        let paths: Vec<String> = listing
            .folders
            .iter()
            .map(|name| inside(&listing.folder, name))
            .collect();
        let tiles = listing
            .folders
            .iter()
            .zip(&paths)
            .map(|(name, path)| Folder {
                name: name.clone().into(),
                note: match self.picks.under(path) {
                    0 => SharedString::default(),
                    picked => format!("{picked} selected").into(),
                },
            })
            .collect();
        let location = location.clone();
        Some(FolderTiles::new("folders", tiles).on_open(cx.listener(
            move |this, at: &usize, _, cx| {
                this.open_folder(location.clone(), paths[*at].clone(), cx)
            },
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(folder: &str, name: &str, can_read: bool) -> FileSet {
        FileSet {
            name: name.into(),
            format: None,
            covers: None,
            files: vec![FileInfo {
                name: name.into(),
                path: format!("{folder}/{name}"),
                size: 10,
                modified: None,
                identity: None,
                can_read,
            }],
        }
    }

    #[test]
    fn folders_open_and_close_along_the_path() {
        let server = Location::Server("web".into());
        let cloud = Location::Cloud("s3://logs".into());
        let up = |location, folder| up_from(location, folder);
        assert_eq!(up(&server, "/var/log/"), Some("/var".into()));
        assert_eq!(up(&server, "/var"), Some("/".into()));
        assert_eq!(up(&server, "/"), None);
        assert_eq!(up(&server, "~/logs"), Some("~".into()));
        assert_eq!(up(&server, "logs"), Some("~".into()));
        assert_eq!(up(&server, "~"), None);
        assert_eq!(up(&server, ""), None);
        assert_eq!(up(&cloud, "app/production"), Some("app".into()));
        assert_eq!(up(&cloud, "app"), Some(String::new()));
        assert_eq!(up(&cloud, ""), None);
        assert_eq!(inside("", "app"), "app");
        assert_eq!(inside("/", "var"), "/var");
        assert_eq!(inside("/var/log/", "nginx"), "/var/log/nginx");
        assert_eq!(inside("app", "production"), "app/production");
    }

    #[test]
    fn picks_stay_as_folders_change() {
        let mut picks = Picks::default();
        let top = set("/var/log", "syslog", true);
        let web = set("/var/log/nginx", "access.log", true);
        let old = set("/var/log/nginx/old", "access.log", true);
        picks.put("/var/log/", &top, true);
        picks.put("/var/log/nginx", &web, true);
        picks.put("/var/log/nginx/old", &old, true);
        picks.put("/var/log", &set("/var/log", "auth.log", false), true);
        assert!(picks.holds(&top) && picks.holds(&web) && picks.holds(&old));
        assert_eq!((picks.len(), picks.folders()), (3, 3));
        assert_eq!(picks.under("/var/log/nginx"), 2);
        assert_eq!(picks.under("/var/log/nginx/old"), 1);
        assert_eq!(picks.under("/var/log/ng"), 0);
        picks.put("/var/log/nginx", &web, false);
        assert_eq!(picks.under("/var/log/nginx"), 1);
        assert_eq!(picks.sizes(), [10, 10]);
        assert_eq!(picks.take().len(), 2);
        assert_eq!(picks.len(), 0);
    }
}
