//! The record of what was cleaned up in Knoll. Folders moved to the trash are restored from here.
use crate::actions::{Action, Kind};
use crate::collect::Inventory;
use crate::lang::tr;
use crate::parse::without_version;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, sync::Mutex};

const MOST: usize = 500;
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Done {
    /// Milliseconds since 1970. Also used as the number that identifies a record.
    pub at: u64,
    pub section: String,
    pub name: String,
    pub path: String,
    pub size: Option<u64>,
    /// trash, unlink, remove, off, on. uninstall means the uninstaller was opened; it becomes uninstalled once the app is seen to be gone.
    pub what: String,
    #[serde(default)]
    pub restored: bool,
    /// Leftover folders that seem to belong to a removed app. This can be wrong, so they are only shown, never deleted.
    #[serde(default)]
    pub left: Vec<String>,
}

#[derive(Serialize)]
pub struct Shown {
    #[serde(flatten)]
    done: Done,
    /// It is still in the trash and its original place is free.
    restorable: bool,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn what(action: &Action) -> &'static str {
    match &action.kind {
        Kind::Trash { .. } => "trash",
        Kind::Unlink { .. } => "unlink",
        #[cfg(windows)]
        Kind::Uninstall { .. } => "uninstall",
        Kind::Run { .. } if action.label == tr("끄기", "Turn off") => "off",
        Kind::Run { .. } if action.label == tr("켜기", "Turn on") => "on",
        Kind::Run { .. } => "remove",
    }
}

fn read(folder: &Path) -> Vec<Done> {
    fs::read(folder.join("done.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Keeps another record from slipping in between reading and writing back.
fn change(folder: &Path, edit: impl FnOnce(&mut Vec<Done>)) {
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = read(folder);
    edit(&mut list);
    let extra = list.len().saturating_sub(MOST);
    list.drain(..extra);
    crate::saved::write(folder, "done", &serde_json::json!(list));
}

pub fn add(folder: &Path, mut done: Done) {
    change(folder, |list| {
        // When several items are cleaned up at once, they can finish in the same millisecond.
        done.at = done.at.max(list.last().map_or(0, |d| d.at + 1));
        list.push(done);
    });
}

/// An uninstaller finishes outside Knoll and can be cancelled. Record it as removed only when the app is gone from the list.
pub fn settle(folder: &Path, inventory: &Inventory) {
    let opened = |d: &Done| d.what.starts_with("uninstall");
    if inventory.partial.contains(&"apps") || !read(folder).iter().any(opened) {
        return;
    }
    // Do not treat an app that was updated in the meantime as removed.
    let same = |a: &str, b: &str| without_version(a).eq_ignore_ascii_case(without_version(b));
    let here = |d: &Done| inventory.sections.iter().filter(|s| s.id == "apps").flat_map(|s| &s.items).any(|i| same(&i.name, &d.name));
    change(folder, |list| {
        for done in list.iter_mut().filter(|d| opened(d)) {
            // The folder of a reinstalled app is not a leftover.
            done.left = if here(done) { vec![] } else { left(done, inventory, &roots()) };
            if !here(done) {
                done.what = "uninstalled".into();
            }
        }
    });
}

/// Where apps keep settings and data
fn roots() -> Vec<PathBuf> {
    let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let local = folder("LOCALAPPDATA");
    let inside = |name: &str| local.as_ref().map(|l| l.join(name));
    [folder("APPDATA"), local.clone(), inside("Programs"), inside(r"..\LocalLow"), folder("ProgramData"), folder("ProgramFiles"), folder("ProgramFiles(x86)")].into_iter().flatten().collect()
}

/// Looks only at the install folder and folders with exactly the app's name. Leaves out any that may belong to a remaining app or to the same company.
fn left(done: &Done, inventory: &Inventory, roots: &[PathBuf]) -> Vec<String> {
    let plain = |name: &str| name.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let lower = |path: &Path| PathBuf::from(std::path::absolute(path).unwrap_or_default().to_string_lossy().to_lowercase());
    let apps: Vec<_> = inventory.sections.iter().filter(|s| s.id == "apps").flat_map(|s| &s.items).collect();
    let paths: Vec<PathBuf> = apps.iter().filter(|i| !i.path.is_empty()).map(|i| lower(Path::new(&i.path))).collect();
    let names: HashSet<String> = apps.iter().flat_map(|i| [plain(&i.name), plain(without_version(&i.name)), plain(&i.detail)]).collect();
    let name = plain(without_version(&done.name));
    let same = roots.iter().flat_map(|r| fs::read_dir(r).into_iter().flatten().flatten()).map(|f| f.path()).filter(|p| name.chars().count() > 2 && p.file_name().is_some_and(|f| plain(&f.to_string_lossy()) == name));
    let mut found: Vec<PathBuf> = vec![];
    for path in Some(PathBuf::from(&done.path)).filter(|p| p.is_absolute()).into_iter().chain(same) {
        let path = std::path::absolute(path).unwrap_or_default();
        let key = lower(&path);
        let shared = paths.iter().any(|p| p.starts_with(&key) || key.starts_with(p)) || path.file_name().is_none_or(|f| names.contains(&plain(&f.to_string_lossy())));
        // Shallow folders such as C:\Program Files, and folders shared by several apps
        let common = path.components().count() < 4 || roots.iter().any(|r| lower(r).starts_with(&key)) || ["package cache", "windowsapps"].iter().any(|c| key.components().any(|k| k.as_os_str() == *c));
        let real = path.symlink_metadata().is_ok_and(|m| m.is_dir()) && fs::read_dir(&path).is_ok_and(|mut d| d.next().is_some());
        if real && !shared && !common && !found.iter().any(|f| key.starts_with(lower(f))) {
            found.push(path);
        }
    }
    found.into_iter().map(|p| p.display().to_string()).collect()
}

/// Opens a leftover folder in Explorer. The page sends only a number.
pub fn open_left(folder: &Path, at: u64, number: usize) {
    let path = read(folder).into_iter().find(|d| d.at == at).and_then(|d| d.left.into_iter().nth(number));
    #[cfg(windows)]
    if let Some(path) = path.filter(|p| Path::new(p).is_dir()) {
        let _ = crate::native::open(&path, "");
    }
    #[cfg(not(windows))]
    drop(path);
}

/// Newest first.
pub fn list(folder: &Path) -> Vec<Shown> {
    let found = read(folder);
    let bin = if found.iter().any(|d| d.what == "trash" && !d.restored) { bin() } else { vec![] };
    found.into_iter().rev().map(|done| Shown { restorable: in_bin(&bin, &done).is_some(), done }).collect()
}

pub fn restore(folder: &Path, at: u64) -> Result<(), String> {
    let done = read(folder).into_iter().find(|d| d.at == at).ok_or(tr("기록을 찾지 못했습니다.", "Could not find this record."))?;
    let bin = bin();
    let item = in_bin(&bin, &done).ok_or(tr("휴지통에 없거나 원래 자리에 다른 폴더가 있어 되돌릴 수 없습니다.", "It is no longer in the bin, or something else is in its place, so it cannot be put back."))?;
    put_back(item)?;
    change(folder, |list| list.iter_mut().filter(|d| d.at == at).for_each(|d| d.restored = true));
    Ok(())
}

#[cfg(windows)]
type InBin = trash::TrashItem;
#[cfg(not(windows))]
type InBin = ();

#[cfg(windows)]
fn bin() -> Vec<InBin> {
    trash::os_limited::list().unwrap_or_default()
}

/// The same folder may have been deleted several times, so pick only the one whose deletion time also matches.
#[cfg(windows)]
fn in_bin<'a>(bin: &'a [InBin], done: &Done) -> Option<&'a InBin> {
    if done.what != "trash" || done.restored || Path::new(&done.path).symlink_metadata().is_ok() {
        return None;
    }
    let near = |item: &InBin| (done.at / 1000).cast_signed().abs_diff(item.time_deleted);
    // For a large folder, the move starts and ends at different times. The record keeps the end time.
    let same = bin.iter().filter(|i| i.original_path().to_string_lossy().eq_ignore_ascii_case(&done.path) && near(i) < 1800);
    same.min_by_key(|i| near(i))
}

#[cfg(windows)]
fn put_back(item: &InBin) -> Result<(), String> {
    trash::os_limited::restore_all([item.clone()]).map_err(|e| e.to_string())
}

// macOS does not tell where an item in the trash came from.
#[cfg(not(windows))]
fn bin() -> Vec<InBin> {
    vec![]
}

#[cfg(not(windows))]
fn in_bin<'a>(_: &'a [InBin], _: &Done) -> Option<&'a InBin> {
    None
}

#[cfg(not(windows))]
fn put_back((): &InBin) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_records_in_order() {
        let folder = std::env::temp_dir().join(format!("knoll-done-{}", std::process::id()));
        let done = |n: usize| Done { at: 5, section: "dev".into(), name: n.to_string(), path: String::new(), size: None, what: "off".into(), restored: false, left: vec![] };
        (0..MOST + 3).for_each(|n| add(&folder, done(n)));
        let found = list(&folder);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!((found.len(), found[0].done.name.as_str(), found[MOST - 1].done.name.as_str()), (MOST, "502", "3"));
        assert!(found[0].done.at > found[1].done.at && !found[0].restorable);
    }

    #[test]
    fn only_apps_that_left_the_list_count_as_uninstalled() {
        use crate::collect::{Item, Section};
        let folder = std::env::temp_dir().join(format!("knoll-settle-{}", std::process::id()));
        for name in ["Gone 1.0", "Updated 1.0"] {
            add(&folder, Done { at: 1, section: "apps".into(), name: name.into(), path: String::new(), size: None, what: "uninstall".into(), restored: false, left: vec![] });
        }
        let list_of = |partial| Inventory { host: String::new(), sections: vec![Section { id: "apps", label: "", items: vec![Item { name: "Updated 2.0".into(), ..Default::default() }] }], warnings: vec![], advisers: vec![], partial };
        settle(&folder, &list_of(vec!["apps"]));
        let unread: Vec<_> = read(&folder).into_iter().map(|d| d.what).collect();
        settle(&folder, &list_of(vec![]));
        let found: Vec<_> = read(&folder).into_iter().map(|d| d.what).collect();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!((unread, found), (vec!["uninstall".to_string(); 2], vec!["uninstalled".into(), "uninstall".into()]));
    }

    #[cfg(windows)]
    #[test]
    fn left_folders_belong_to_no_other_app() {
        use crate::collect::{Item, Section};
        let root = std::env::temp_dir().join(format!("knoll-left-{}", std::process::id()));
        for name in [r"Local\My-App\data", r"Local\My-App 2\x", r"Local\Maker\x", r"Local\Empty", r"Roaming\Suite\Other", r"Local\Suite\x", r"Files\Old\bin"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let app = |name: &str, maker: &str, path: &str| Item { name: name.into(), detail: maker.into(), path: root.join(path).display().to_string(), ..Default::default() };
        let inventory = Inventory { host: String::new(), sections: vec![Section { id: "apps", label: "", items: vec![app("Other", "Maker", r"Roaming\Suite\Other")] }], warnings: vec![], advisers: vec![], partial: vec![] };
        let roots = [root.join("Local"), root.join("Roaming")];
        let find = |name: &str, path: &str| {
            let done = Done { at: 1, section: "apps".into(), name: name.into(), path: if path.is_empty() { String::new() } else { root.join(path).display().to_string() }, size: None, what: "uninstalled".into(), restored: false, left: vec![] };
            left(&done, &inventory, &roots).iter().map(|p| Path::new(p).strip_prefix(&root).unwrap().display().to_string()).collect::<Vec<_>>()
        };
        let found = [find("My App 3.1", r"Files\Old"), find("Maker", ""), find("Empty", ""), find("Suite", ""), find("x", "Local"), find("Gone", r"Files\None")];
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [vec![r"Files\Old".to_string(), r"Local\My-App".into()], vec![], vec![], vec![r"Local\Suite".into()], vec![], vec![]]);
    }

    /// Puts a test folder in the real trash and restores it.
    #[cfg(windows)]
    #[test]
    fn a_trashed_folder_comes_back() {
        let root = std::env::temp_dir().join(format!("knoll-back-{}", std::process::id()));
        let target = root.join("node_modules");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("a.txt"), "내용").unwrap();
        let path = fs::canonicalize(&target).unwrap().display().to_string().replace(r"\\?\", "");
        Action::new("", Kind::Trash { path: path.clone().into() }).execute().unwrap();
        add(&root, Done { at: now(), section: "dev".into(), name: "x".into(), path, size: None, what: "trash".into(), restored: false, left: vec![] });
        let before = list(&root);
        assert!(before[0].restorable && !target.exists());
        restore(&root, before[0].done.at).unwrap();
        let text = fs::read_to_string(target.join("a.txt")).unwrap();
        let after = list(&root);
        let again = restore(&root, before[0].done.at);
        fs::remove_dir_all(&root).unwrap();
        assert!(text == "내용" && after[0].done.restored && !after[0].restorable && again.is_err());
    }
}
