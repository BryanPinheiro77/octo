use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::orchestrator::relay;
use crate::paths::Home;

pub const FILE: &str = "views.json";
const LOCK_FILE: &str = "views.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);

pub type Stamp = Option<(SystemTime, u64)>;
pub const MAX_VIEWS: usize = 50;
pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_FILTER_CHARS: usize = 300;
pub const SORTS: [&str; 6] = ["manual", "waiting", "activity", "lines", "name", "usage"];
const EMPTY_NAME: &str = "give the view a name";
const NAME_TOO_LONG: &str = "a view name can have up to 60 characters";
const FILTER_TOO_LONG: &str = "that filter is too long to save";
const NOTHING_TO_SAVE: &str = "set a filter or a sort before saving a view";
const BAD_SORT: &str = "that sort is not known";
const TAKEN: &str = "there is already a view with that name";
const TOO_MANY: &str = "too many saved views; delete some first";
const UNKNOWN: &str = "that view no longer exists";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedView {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub filter: String,
    #[serde(default = "manual")]
    pub sort: String,
}

fn manual() -> String {
    SORTS[0].to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Views {
    views: Vec<SavedView>,
    next: u64,
}

fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(EMPTY_NAME.to_string());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NAME_TOO_LONG.to_string());
    }
    Ok(name.to_string())
}

fn clean_setup(filter: &str, sort: &str) -> Result<(String, String), String> {
    let filter = filter.trim();
    if filter.chars().count() > MAX_FILTER_CHARS {
        return Err(FILTER_TOO_LONG.to_string());
    }
    if !SORTS.contains(&sort) {
        return Err(BAD_SORT.to_string());
    }
    if filter.is_empty() && sort == SORTS[0] {
        return Err(NOTHING_TO_SAVE.to_string());
    }
    Ok((filter.to_string(), sort.to_string()))
}

impl Views {
    pub fn views(&self) -> &[SavedView] {
        &self.views
    }

    fn position(&self, id: u64) -> Result<usize, String> {
        self.views.iter().position(|view| view.id == id).ok_or_else(|| UNKNOWN.to_string())
    }

    fn free(&self, name: &str, except: Option<u64>) -> Result<(), String> {
        let taken =
            self.views.iter().any(|view| Some(view.id) != except && view.name.to_lowercase() == name.to_lowercase());
        if taken { Err(TAKEN.to_string()) } else { Ok(()) }
    }

    pub fn add(&mut self, name: &str, filter: &str, sort: &str) -> Result<u64, String> {
        let name = clean_name(name)?;
        let (filter, sort) = clean_setup(filter, sort)?;
        self.free(&name, None)?;
        if self.views.len() >= MAX_VIEWS {
            return Err(TOO_MANY.to_string());
        }
        let id = self.views.iter().map(|view| view.id).max().unwrap_or(0).max(self.next) + 1;
        self.next = id;
        self.views.push(SavedView { id, name, filter, sort });
        Ok(id)
    }

    pub fn update(&mut self, id: u64, filter: &str, sort: &str) -> Result<(), String> {
        let at = self.position(id)?;
        let (filter, sort) = clean_setup(filter, sort)?;
        self.views[at].filter = filter;
        self.views[at].sort = sort;
        Ok(())
    }

    pub fn rename(&mut self, id: u64, name: &str) -> Result<(), String> {
        let at = self.position(id)?;
        let name = clean_name(name)?;
        self.free(&name, Some(id))?;
        self.views[at].name = name;
        Ok(())
    }

    pub fn shift(&mut self, id: u64, by: i32) -> Result<(), String> {
        let at = self.position(id)?;
        let to = (at as i64 + i64::from(by)).clamp(0, self.views.len() as i64 - 1) as usize;
        let view = self.views.remove(at);
        self.views.insert(to, view);
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let at = self.position(id)?;
        self.views.remove(at);
        Ok(())
    }
}

pub fn path(home: &Home) -> PathBuf {
    home.root().join(FILE)
}

pub fn stamp(home: &Home) -> Stamp {
    let meta = std::fs::metadata(path(home)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub fn edit(home: &Home, change: impl FnOnce(&mut Views) -> Result<(), String>) -> Result<Views, String> {
    let _shared = relay::lock_for(&home.root().join(LOCK_FILE), LOCK_WAIT).map_err(|err| err.to_string())?;
    let mut views = load(home);
    change(&mut views)?;
    save(home, &views).map_err(|err| format!("could not keep the saved views: {err}"))?;
    Ok(views)
}

pub fn load(home: &Home) -> Views {
    fsutil::read_json_opt::<Views>(&path(home)).ok().flatten().unwrap_or_default()
}

pub fn save(home: &Home, views: &Views) -> io::Result<()> {
    if views.views.is_empty() && views.next == 0 {
        return fsutil::remove_file_if_exists(&path(home));
    }
    fsutil::write_json_atomic(&path(home), views)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::now_ms;

    fn names(views: &Views) -> Vec<&str> {
        views.views().iter().map(|view| view.name.as_str()).collect()
    }

    fn three() -> Views {
        let mut views = Views::default();
        views.add("Waiting", "is:waiting", "waiting").unwrap();
        views.add("Claude", "agent:claude", "manual").unwrap();
        views.add("Sorted", "", "name").unwrap();
        views
    }

    #[test]
    fn a_view_keeps_its_name_filter_and_sort_and_gets_a_new_id() {
        let mut views = Views::default();
        let first = views.add("  Waiting  ", " is:waiting ", "waiting").unwrap();
        let second = views.add("Claude", "agent:claude", "manual").unwrap();
        assert_ne!(first, second);
        assert_eq!(
            views.views()[0],
            SavedView { id: first, name: "Waiting".into(), filter: "is:waiting".into(), sort: "waiting".into() }
        );
    }

    #[test]
    fn a_view_needs_a_filter_or_a_sort_a_known_sort_and_a_name_within_the_limits() {
        let mut views = Views::default();
        assert_eq!(views.add("x", "", "manual").unwrap_err(), NOTHING_TO_SAVE);
        assert_eq!(views.add("x", "is:done", "random").unwrap_err(), BAD_SORT);
        assert_eq!(views.add("   ", "is:done", "manual").unwrap_err(), EMPTY_NAME);
        assert_eq!(views.add(&"a".repeat(MAX_NAME_CHARS + 1), "is:done", "manual").unwrap_err(), NAME_TOO_LONG);
        assert_eq!(views.add("x", &"a".repeat(MAX_FILTER_CHARS + 1), "manual").unwrap_err(), FILTER_TOO_LONG);
        assert!(views.add(&"é".repeat(MAX_NAME_CHARS), "is:done", "manual").is_ok(), "the limit counts characters");
        assert_eq!(views.views().len(), 1);
    }

    #[test]
    fn names_are_unique_ignoring_case_and_the_number_of_views_is_bounded() {
        let mut views = Views::default();
        views.add("Waiting", "is:waiting", "manual").unwrap();
        assert_eq!(views.add("waiting", "is:done", "manual").unwrap_err(), TAKEN);
        for number in 1..MAX_VIEWS {
            views.add(&format!("view {number}"), "is:done", "manual").unwrap();
        }
        assert_eq!(views.add("one more", "is:done", "manual").unwrap_err(), TOO_MANY);
        assert_eq!(views.views().len(), MAX_VIEWS);
    }

    #[test]
    fn updating_replaces_the_setup_and_renaming_keeps_it() {
        let mut views = three();
        let id = views.views()[1].id;
        views.update(id, "agent:codex", "lines").unwrap();
        views.rename(id, "Codex").unwrap();
        assert_eq!(
            views.views()[1],
            SavedView { id, name: "Codex".into(), filter: "agent:codex".into(), sort: "lines".into() }
        );
        views.rename(id, "codex").unwrap();
        assert_eq!(views.rename(id, "waiting").unwrap_err(), TAKEN);
        assert_eq!(views.update(id, "", "manual").unwrap_err(), NOTHING_TO_SAVE);
        assert_eq!(views.update(99, "is:done", "manual").unwrap_err(), UNKNOWN);
        assert_eq!(views.rename(99, "x").unwrap_err(), UNKNOWN);
    }

    #[test]
    fn moving_shifts_a_view_and_stops_at_the_ends() {
        let mut views = three();
        let id = views.views()[2].id;
        views.shift(id, -1).unwrap();
        assert_eq!(names(&views), ["Waiting", "Sorted", "Claude"]);
        views.shift(id, -9).unwrap();
        assert_eq!(names(&views), ["Sorted", "Waiting", "Claude"]);
        views.shift(id, 9).unwrap();
        assert_eq!(names(&views), ["Waiting", "Claude", "Sorted"]);
        assert_eq!(views.shift(99, 1).unwrap_err(), UNKNOWN);
    }

    #[test]
    fn deleting_never_reuses_an_id() {
        let mut views = three();
        let last = views.views()[2].id;
        views.remove(last).unwrap();
        let again = views.add("Again", "is:done", "manual").unwrap();
        assert!(again > last);
        assert_eq!(views.remove(last).unwrap_err(), UNKNOWN);
        assert_eq!(names(&views), ["Waiting", "Claude", "Again"]);
    }

    #[test]
    fn the_wire_format_is_stable_for_the_phone() {
        let mut views = Views::default();
        views.add("Waiting", "is:waiting", "waiting").unwrap();
        let text = serde_json::to_string(views.views()).unwrap();
        assert_eq!(text, r#"[{"id":1,"name":"Waiting","filter":"is:waiting","sort":"waiting"}]"#);
        let old: SavedView = serde_json::from_str(r#"{"id":2,"name":"x"}"#).unwrap();
        assert_eq!((old.filter.as_str(), old.sort.as_str()), ("", "manual"));
    }

    fn temp_home(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("orkai-views-{tag}-{}-{}", std::process::id(), now_ms()));
        let home = Home::at(&dir);
        home.ensure().unwrap();
        home
    }

    #[test]
    fn the_views_survive_a_restart_and_an_emptied_list_keeps_its_counter_so_an_id_is_never_reused() {
        let home = temp_home("persist");
        assert_eq!(load(&home), Views::default());
        let kept = edit(&home, |views| views.add("Waiting", "is:waiting", "manual").map(|_| ())).unwrap();
        assert_eq!(load(&home), kept);
        let id = kept.views()[0].id;
        edit(&home, |views| views.remove(id)).unwrap();
        assert!(load(&home).views().is_empty());
        let again = edit(&home, |views| views.add("Waiting", "is:waiting", "manual").map(|_| ())).unwrap();
        assert!(again.views()[0].id > id, "the new view must not take the id of the deleted one");
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_failed_change_writes_nothing_and_each_edit_starts_from_the_file() {
        let home = temp_home("edit");
        edit(&home, |views| views.add("One", "is:done", "manual").map(|_| ())).unwrap();
        let before = std::fs::read(path(&home)).unwrap();
        assert!(edit(&home, |views| views.add("one", "is:done", "manual").map(|_| ())).is_err());
        assert_eq!(std::fs::read(path(&home)).unwrap(), before);
        let other = load(&home);
        edit(&home, |views| views.add("Two", "is:idle", "manual").map(|_| ())).unwrap();
        let merged = edit(&home, |views| views.add("Three", "is:idle", "name").map(|_| ())).unwrap();
        assert_eq!(names(&merged), ["One", "Two", "Three"]);
        assert_eq!(other.views().len(), 1);
        let _ = std::fs::remove_dir_all(home.root());
    }

    #[test]
    fn a_damaged_file_means_no_views() {
        let home = temp_home("damaged");
        std::fs::write(path(&home), "{ not json").unwrap();
        assert_eq!(load(&home), Views::default());
        let _ = std::fs::remove_dir_all(home.root());
    }
}
