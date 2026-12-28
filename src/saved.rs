//! 마지막으로 읽은 목록. 창을 열면 먼저 보여 주고, 새로 읽은 목록이 오면 바꾼다.
use crate::lang::tr;
use crate::collect::Inventory;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::{fs, path::Path};

/// 다른 버전이나 다른 언어로 남긴 목록을 가려내는 표시
fn version() -> String {
    format!("{} {}", env!("CARGO_PKG_VERSION"), tr("ko", "en"))
}

pub fn save(folder: &Path, inventory: &Inventory, sizes: &HashMap<String, u64>, plugins: &HashMap<String, (String, String)>) {
    let mut list = json!(inventory);
    for item in list["sections"].as_array_mut().into_iter().flatten().filter_map(|s| s["items"].as_array_mut()).flatten() {
        // 동작의 번호는 실행할 때마다 새로 매기므로, 남겨 두면 다른 항목을 지울 수 있다.
        item["actions"] = json!([]);
    }
    list["warnings"] = json!([]);
    let text = json!({ "version": version(), "list": list, "sizes": sizes, "plugins": plugins }).to_string();
    // 쓰다가 꺼져도 반쯤 쓴 파일이 남지 않게 이름을 바꿔 넣는다.
    let new = folder.join("list.new");
    let _ = fs::create_dir_all(folder);
    if fs::write(&new, text).is_ok() {
        let _ = fs::rename(new, folder.join("list.json"));
    }
}

pub fn load(folder: &Path) -> Option<Value> {
    let saved: Value = serde_json::from_slice(&fs::read(folder.join("list.json")).ok()?).ok()?;
    // 다른 버전이 남긴 목록은 모양이 다를 수 있다.
    (saved["version"] == version() && saved["list"]["sections"].is_array()).then_some(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Action;
    use crate::collect::{Item, Section};

    #[test]
    fn saved_lists_carry_no_actions() {
        let folder = std::env::temp_dir().join(format!("knoll-saved-{}", std::process::id()));
        let item = Item { name: "도구".into(), actions: Action::run("제거", "npm", &["uninstall"], "x").into_iter().collect(), ..Default::default() };
        assert_eq!(item.actions.len(), 1);
        let list = Inventory { host: "PC".into(), sections: vec![Section { id: "packages", label: "CLI", items: vec![item] }], warnings: vec!["경고".into()] };
        save(&folder, &list, &HashMap::from([("a".into(), 3)]), &HashMap::new());
        let found = load(&folder);
        fs::write(folder.join("list.json"), "{\"version\":").unwrap();
        let broken = load(&folder);
        fs::remove_dir_all(&folder).unwrap();
        let found = found.unwrap();
        let item = &found["list"]["sections"][0]["items"][0];
        assert!(item["name"] == "도구" && item["actions"] == json!([]) && found["list"]["warnings"] == json!([]) && found["sizes"]["a"] == 3);
        assert!(broken.is_none());
    }
}
