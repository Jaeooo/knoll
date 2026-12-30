//! Knoll에서 정리한 것의 기록. 휴지통으로 옮긴 폴더는 여기서 되돌린다.
use crate::actions::{Action, Kind};
use crate::collect::Inventory;
use crate::lang::tr;
use crate::parse::without_version;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, sync::Mutex};

const MOST: usize = 500;
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Done {
    /// 1970년부터의 밀리초. 기록을 가리키는 번호로도 쓴다.
    pub at: u64,
    pub section: String,
    pub name: String,
    pub path: String,
    pub size: Option<u64>,
    /// trash, unlink, remove, off, on. uninstall은 제거 프로그램을 연 것이고, 앱이 사라진 것을 보면 uninstalled로 바꾼다.
    pub what: String,
    #[serde(default)]
    pub restored: bool,
}

#[derive(Serialize)]
pub struct Shown {
    #[serde(flatten)]
    done: Done,
    /// 휴지통에 아직 있고 원래 자리가 비어 있다.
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

/// 읽고 고쳐 쓰는 사이에 다른 기록이 끼어들지 않게 한다.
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
        // 한꺼번에 정리하면 같은 밀리초에 끝날 수 있다.
        done.at = done.at.max(list.last().map_or(0, |d| d.at + 1));
        list.push(done);
    });
}

/// 제거 프로그램은 Knoll 밖에서 끝나고 취소할 수도 있다. 목록에서 사라졌을 때만 지운 것으로 적는다.
pub fn settle(folder: &Path, inventory: &Inventory) {
    let waiting = |d: &Done| d.what == "uninstall";
    if inventory.partial.contains(&"apps") || !read(folder).iter().any(waiting) {
        return;
    }
    // 그사이 새 버전으로 바뀐 앱을 지운 것으로 보지 않는다.
    let same = |a: &str, b: &str| without_version(a).eq_ignore_ascii_case(without_version(b));
    let here = |d: &Done| inventory.sections.iter().filter(|s| s.id == "apps").flat_map(|s| &s.items).any(|i| same(&i.name, &d.name));
    change(folder, |list| list.iter_mut().filter(|d| waiting(d) && !here(d)).for_each(|d| d.what = "uninstalled".into()));
}

/// 새것부터 보인다.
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

/// 같은 폴더를 여러 번 지웠을 수 있으므로 지운 때까지 맞는 것만 고른다.
#[cfg(windows)]
fn in_bin<'a>(bin: &'a [InBin], done: &Done) -> Option<&'a InBin> {
    if done.what != "trash" || done.restored || Path::new(&done.path).symlink_metadata().is_ok() {
        return None;
    }
    let near = |item: &InBin| (done.at / 1000).cast_signed().abs_diff(item.time_deleted);
    // 큰 폴더는 옮기기 시작한 때와 끝난 때가 다르다. 기록에는 끝난 때를 적는다.
    let same = bin.iter().filter(|i| i.original_path().to_string_lossy().eq_ignore_ascii_case(&done.path) && near(i) < 1800);
    same.min_by_key(|i| near(i))
}

#[cfg(windows)]
fn put_back(item: &InBin) -> Result<(), String> {
    trash::os_limited::restore_all([item.clone()]).map_err(|e| e.to_string())
}

// macOS는 휴지통에 든 것의 원래 자리를 알려 주지 않는다.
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
        let done = |n: usize| Done { at: 5, section: "dev".into(), name: n.to_string(), path: String::new(), size: None, what: "off".into(), restored: false };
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
            add(&folder, Done { at: 1, section: "apps".into(), name: name.into(), path: String::new(), size: None, what: "uninstall".into(), restored: false });
        }
        let list_of = |partial| Inventory { host: String::new(), sections: vec![Section { id: "apps", label: "", items: vec![Item { name: "Updated 2.0".into(), ..Default::default() }] }], warnings: vec![], advisers: vec![], partial };
        settle(&folder, &list_of(vec!["apps"]));
        let unread: Vec<_> = read(&folder).into_iter().map(|d| d.what).collect();
        settle(&folder, &list_of(vec![]));
        let found: Vec<_> = read(&folder).into_iter().map(|d| d.what).collect();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!((unread, found), (vec!["uninstall".to_string(); 2], vec!["uninstalled".into(), "uninstall".into()]));
    }

    /// 진짜 휴지통에 시험 폴더를 넣었다가 되돌린다.
    #[cfg(windows)]
    #[test]
    fn a_trashed_folder_comes_back() {
        let root = std::env::temp_dir().join(format!("knoll-back-{}", std::process::id()));
        let target = root.join("node_modules");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("a.txt"), "내용").unwrap();
        let path = fs::canonicalize(&target).unwrap().display().to_string().replace(r"\\?\", "");
        Action::new("", Kind::Trash { path: path.clone().into() }).execute().unwrap();
        add(&root, Done { at: now(), section: "dev".into(), name: "x".into(), path, size: None, what: "trash".into(), restored: false });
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
