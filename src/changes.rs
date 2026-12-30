//! 지난번과 견주어 바뀐 것. 하루에 하나씩 이름과 용량만 남기고, 7일 전 것과 비교한다.
use crate::collect::Inventory;
use crate::parse::without_version;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::{fs, path::Path};

const DAY: u64 = 86_400_000;
/// 용량은 늘 조금씩 바뀌므로 이만큼 달라진 것만 보인다.
const NOTICED: u64 = 512 << 20;
/// 개발 폴더는 일하는 동안 생기고 사라지므로 용량만 견준다.
const WATCHED: [&str; 5] = ["startup", "apps", "packages", "plugins", "dev"];

/// 분류 이름, 버전을 뗀 소문자 이름의 순서로 찾는다. 값은 보일 이름과 용량이다.
type Items = BTreeMap<String, BTreeMap<String, (String, Option<u64>)>>;

#[derive(Serialize, Deserialize)]
struct Seen {
    at: u64,
    items: Items,
}

#[derive(Serialize, Debug, Default, PartialEq)]
pub struct Changes {
    since: u64,
    /// 견줄 수 있는 용량이 모두 합해 늘거나 준 바이트
    total: i64,
    added: Vec<Change>,
    gone: Vec<Change>,
    resized: Vec<Change>,
}

#[derive(Serialize, Debug, PartialEq)]
struct Change {
    section: String,
    name: String,
    size: Option<i64>,
}

/// 지금 목록을 남기고 바뀐 것을 돌려준다. 견줄 지난 목록이 없으면 None이다.
pub fn record(folder: &Path, inventory: &Inventory, sizes: &HashMap<String, u64>, now: u64) -> Option<Changes> {
    let mut seen: Vec<Seen> = fs::read(folder.join("seen.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // 시계를 되돌렸을 때 앞날의 기록이 남아 있지 않게 한다.
    seen.retain(|s| s.at / DAY < now / DAY);
    let base = seen.iter().rposition(|s| s.at + 7 * DAY <= now).unwrap_or(0);
    seen.drain(..base);
    let items = items(inventory, sizes);
    let changes = seen.first().map(|old| compare(old, &items));
    seen.push(Seen { at: now, items });
    crate::saved::write(folder, "seen", &serde_json::json!(seen));
    changes
}

/// 다 읽지 못한 분류는 빼 둔다. 넣으면 모두 지워졌다가 새로 생긴 것으로 보인다.
fn items(inventory: &Inventory, sizes: &HashMap<String, u64>) -> Items {
    let mut found = Items::new();
    for section in inventory.sections.iter().filter(|s| WATCHED.contains(&s.id) && !inventory.partial.contains(&s.id)) {
        let list = found.entry(section.id.into()).or_default();
        for item in &section.items {
            let size = item.size.or_else(|| sizes.get(&item.path).copied());
            let (_, sum) = list.entry(without_version(&item.name).to_lowercase()).or_insert_with(|| (item.name.clone(), None));
            *sum = sum.map_or(size, |s| Some(s + size.unwrap_or(0)));
        }
    }
    found
}

fn compare(old: &Seen, new: &Items) -> Changes {
    let mut changes = Changes { since: old.at, ..Default::default() };
    for (section, new) in new {
        let Some(old) = old.items.get(section) else { continue };
        let change = |name: &str, size| Change { section: section.clone(), name: name.into(), size };
        for (key, (name, size)) in new {
            let size = size.map(u64::cast_signed);
            let before = old.get(key);
            let grown = match before {
                Some((_, before)) => size.zip(*before).map(|(now, before)| now - before.cast_signed()),
                None => size,
            };
            changes.total += grown.unwrap_or(0);
            if before.is_none() && section != "dev" {
                changes.added.push(change(name, size));
            } else if grown.is_some_and(|g| g.unsigned_abs() >= NOTICED) {
                changes.resized.push(change(name, grown));
            }
        }
        for (name, size) in old.iter().filter(|(key, _)| !new.contains_key(*key)).map(|(_, v)| v) {
            let size = size.map(|s| -s.cast_signed());
            changes.total += size.unwrap_or(0);
            if section != "dev" {
                changes.gone.push(change(name, size));
            } else if size.is_some_and(|s| s.unsigned_abs() >= NOTICED) {
                changes.resized.push(change(name, size));
            }
        }
    }
    changes.resized.sort_by_key(|c| std::cmp::Reverse(c.size.map(i64::unsigned_abs)));
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::{Item, Section};

    fn list(apps: &[(&str, u64)], dev: &[(&str, u64)], partial: Vec<&'static str>) -> Inventory {
        let items = |list: &[(&str, u64)]| list.iter().map(|(n, s)| Item { name: (*n).into(), size: Some(*s << 30), ..Default::default() }).collect();
        Inventory { host: String::new(), sections: vec![Section { id: "apps", label: "", items: items(apps) }, Section { id: "dev", label: "", items: items(dev) }], warnings: vec![], advisers: vec![], partial }
    }

    #[test]
    fn compares_with_the_list_of_a_week_ago() {
        let folder = std::env::temp_dir().join(format!("knoll-seen-{}", std::process::id()));
        let see = |day: u64, list: &Inventory| record(&folder, list, &HashMap::new(), (100 + day) * DAY + 5);
        assert_eq!(see(0, &list(&[("A 1.0", 1), ("B", 2)], &[("x/target", 1)], vec![])), None);
        assert_eq!(see(0, &list(&[("A 1.0", 1), ("B", 2)], &[("x/target", 1)], vec![])), None);
        let day_one = see(1, &list(&[("A 2.0", 1), ("B", 2), ("C", 3)], &[("x/target", 1)], vec![])).unwrap();
        assert_eq!((day_one.added.len(), day_one.gone.len(), day_one.total >> 30), (1, 0, 3));
        // 앱을 읽지 못한 날에는 앱이 사라졌다고 하지 않는다.
        let broken = see(2, &list(&[], &[("x/target", 4)], vec!["apps"])).unwrap();
        assert!(broken.gone.is_empty() && broken.resized[0].name == "x/target" && broken.total == 3 << 30);
        // 여드레째에는 첫날 대신 하루 지난 목록과 견준다.
        let later = see(8, &list(&[("A 3.0", 1), ("C", 3)], &[], vec![])).unwrap();
        let kept: Vec<Seen> = serde_json::from_slice(&fs::read(folder.join("seen.json")).unwrap()).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!((later.since, later.added.len(), later.gone[0].name.as_str(), later.total >> 30), (101 * DAY + 5, 0, "B", -3));
        assert_eq!(kept.iter().map(|s| s.at / DAY).collect::<Vec<_>>(), [101, 102, 108]);
    }
}
