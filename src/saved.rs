//! The last list and usage that were read. Shown first when the window opens, then replaced when the new list arrives.
use crate::lang::tr;
use crate::collect::{Inventory, Item};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::{fs, path::Path};

/// A mark that tells apart lists saved by another version or in another language
fn version() -> String {
    format!("{} {}", env!("CARGO_PKG_VERSION"), tr("ko", "en"))
}

pub fn save(folder: &Path, inventory: &Inventory, sizes: &HashMap<String, u64>, plugins: &HashMap<String, (String, String)>) {
    let mut list = json!(inventory);
    for item in list["sections"].as_array_mut().into_iter().flatten().filter_map(|s| s["items"].as_array_mut()).flatten() {
        // Action numbers are assigned anew on every run, so keeping them could delete a different item.
        item["actions"] = json!([]);
        item["running"] = false.into();
    }
    list["warnings"] = json!([]);
    write(folder, "list", &json!({ "version": version(), "list": list, "sizes": sizes, "plugins": plugins }));
}

pub fn save_usage(folder: &Path, items: &[Item]) {
    write(folder, "usage", &json!({ "version": version(), "items": items }));
}

/// Writes to another name and renames it, so that being cut off leaves no half-written file.
pub fn write(folder: &Path, name: &str, value: &Value) {
    let new = folder.join(format!("{name}.new"));
    let _ = fs::create_dir_all(folder);
    if fs::write(&new, value.to_string()).is_ok() {
        let _ = fs::rename(new, folder.join(format!("{name}.json")));
    }
}

/// A file left by another version may have a different shape, so it is not used.
fn read(folder: &Path, name: &str) -> Option<Value> {
    let saved: Value = serde_json::from_slice(&fs::read(folder.join(format!("{name}.json"))).ok()?).ok()?;
    (saved["version"] == version()).then_some(saved)
}

pub fn load(folder: &Path) -> Option<Value> {
    let mut saved = read(folder, "list").filter(|s| s["list"]["sections"].is_array())?;
    saved["usage"] = read(folder, "usage").map_or(json!([]), |mut u| u["items"].take());
    Some(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Action;
    use crate::collect::Section;

    #[test]
    fn saved_lists_carry_no_actions() {
        let folder = std::env::temp_dir().join(format!("knoll-saved-{}", std::process::id()));
        let item = Item { name: "도구".into(), actions: Action::run("제거", "npm", &["uninstall"], "x").into_iter().collect(), ..Default::default() };
        assert_eq!(item.actions.len(), 1);
        let list = Inventory { host: "PC".into(), sections: vec![Section { id: "packages", label: "CLI", items: vec![item] }], warnings: vec!["경고".into()], advisers: vec![], partial: vec![] };
        save(&folder, &list, &HashMap::from([("a".into(), 3)]), &HashMap::new());
        save_usage(&folder, &[Item { name: "opus".into(), ..Default::default() }]);
        let found = load(&folder);
        fs::write(folder.join("list.json"), "{\"version\":").unwrap();
        let broken = load(&folder);
        fs::remove_dir_all(&folder).unwrap();
        let found = found.unwrap();
        let item = &found["list"]["sections"][0]["items"][0];
        assert!(item["name"] == "도구" && item["actions"] == json!([]) && found["list"]["warnings"] == json!([]) && found["sizes"]["a"] == 3 && found["usage"][0]["name"] == "opus");
        assert!(broken.is_none());
    }
}
