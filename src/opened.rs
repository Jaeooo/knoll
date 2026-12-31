//! When an app was last opened. Reads only dates, from the records Windows keeps to order the Start menu and from Steam's records.
use crate::collect::Item;
use crate::native::{filetime, known_folder, running_programs};
use crate::parse::without_version;
use std::collections::HashMap;
use std::{fs, path::Path};
use windows::core::GUID;
use windows_registry::CURRENT_USER;

const RECORDS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";

#[derive(Default)]
pub struct Opened {
    /// Start menu app IDs, executable paths and shortcut names (all lowercase), with the time opened (epoch milliseconds)
    ids: HashMap<String, u64>,
    links: HashMap<String, u64>,
    running: Vec<String>,
}

impl Opened {
    pub fn read() -> Self {
        let mut found = Self { running: running_programs(), ..Default::default() };
        let groups = CURRENT_USER.open(RECORDS);
        let groups = groups.iter().flat_map(|k| k.keys().into_iter().flatten().filter_map(|g| k.open(format!(r"{g}\Count")).ok()));
        for key in groups {
            for (name, value) in key.values().into_iter().flatten() {
                // In the 72-byte value, the last opened time starts at byte 60. It is 0 in records where only a window was seen.
                let time = value.get(60..68).filter(|_| value.len() == 72).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes);
                found.add(&plain(&name), filetime(time));
            }
        }
        found
    }

    fn add(&mut self, name: &str, at: u64) {
        if at == 0 {
            return;
        }
        let name = resolved(name).to_lowercase();
        let link = name.strip_suffix(".lnk").map(|n| n.rsplit('\\').next().unwrap_or_default().to_string());
        let (map, name) = match link {
            Some(link) => (&mut self.links, link),
            None => (&mut self.ids, name),
        };
        let last = map.entry(name).or_default();
        *last = at.max(*last);
    }

    /// Takes the apps with their Start menu IDs and fills in when each was last opened and whether it is running now.
    pub fn fill(&self, apps: &mut [(Item, String)]) {
        for (item, id) in apps.iter_mut() {
            let name = item.name.to_lowercase();
            let by_id = self.ids.get(&resolved(id).to_lowercase());
            let by_link = self.links.get(&name).or_else(|| self.links.get(without_version(&name)));
            item.opened = [by_id.copied(), by_link.copied(), steam(Path::new(&item.path))].into_iter().flatten().max();
        }
        // If apps overlap, such as a game inside the Steam folder, it belongs to the innermost app.
        let folders: Vec<String> = apps.iter().map(|(i, _)| i.path.to_lowercase() + "\\").collect();
        let owner = |path: &str| folders.iter().enumerate().filter(|(_, f)| f.len() > 4 && path.starts_with(f.as_str())).max_by_key(|(_, f)| f.len()).map(|(n, _)| n);
        for (path, at) in &self.ids {
            if let Some(n) = owner(path) {
                apps[n].0.opened = apps[n].0.opened.max(Some(*at));
            }
        }
        for path in &self.running {
            if let Some(n) = owner(path) {
                apps[n].0.running = true;
            }
        }
    }
}

/// Names are written with letters shifted by 13.
fn plain(name: &str) -> String {
    let turn = |c: char, first: u8| char::from((c as u8 - first + 13) % 26 + first);
    name.chars().map(|c| if c.is_ascii_lowercase() { turn(c, b'a') } else if c.is_ascii_uppercase() { turn(c, b'A') } else { c }).collect()
}

/// Replaces the folder ID in `{folder ID}\x.exe` with the real folder.
fn resolved(name: &str) -> String {
    let folder = name.strip_prefix('{').and_then(|n| n.split_once(r"}\")).and_then(|(id, rest)| Some((known_folder(&GUID::try_from(id).ok()?)?, rest)));
    folder.map_or(name.into(), |(folder, rest)| folder.join(rest).display().to_string())
}

/// For Steam games, the manifest files in the library hold the last played time.
fn steam(game: &Path) -> Option<u64> {
    let (name, common) = (game.file_name()?, game.parent()?);
    let library = common.parent().filter(|l| common.ends_with("common") && l.ends_with("steamapps"))?;
    let manifests = fs::read_dir(library).ok()?.flatten().filter(|f| f.file_name().to_string_lossy().starts_with("appmanifest_"));
    manifests.filter_map(|f| fs::read_to_string(f.path()).ok()).find_map(|text| last_played(&text, &name.to_string_lossy()))
}

fn last_played(manifest: &str, folder: &str) -> Option<u64> {
    let value = |key: &str| manifest.lines().find_map(|l| l.trim().strip_prefix(&format!("\"{key}\""))).map(|v| v.trim().trim_matches('"'));
    value("installdir").filter(|d| d.eq_ignore_ascii_case(folder))?;
    value("LastPlayed")?.parse::<u64>().ok().filter(|t| *t > 0).map(|t| t * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_find_their_apps() {
        assert_eq!(plain(r"P:\Hfref\1.RKR"), r"C:\Users\1.EXE");
        assert!(resolved(r"{F38BF404-1D43-42F2-9305-67DE0B28FC23}\x.exe").to_lowercase().ends_with(r"windows\x.exe"));
        let mut opened = Opened { running: vec![r"c:\steam\steam.exe".into()], ..Default::default() };
        for (name, at) in [("Vendor.App", 5), ("Vendor.App", 3), (r"C:\Steam\common\Game\bin\g.exe", 7), (r"C:\x\메모장.lnk", 9), ("Never", 0)] {
            opened.add(name, at);
        }
        let app = |name: &str, path: &str, id: &str| (Item { name: name.into(), path: path.into(), ..Default::default() }, id.to_string());
        let mut apps = [app("A", "", "vendor.app"), app("Steam", r"C:\Steam", ""), app("Game", r"C:\Steam\common\Game", ""), app("메모장 1.2", "", ""), app("Never", "", "Never")];
        opened.fill(&mut apps);
        assert_eq!(apps.each_ref().map(|(i, _)| i.opened), [Some(5), None, Some(7), Some(9), None]);
        assert_eq!(apps.each_ref().map(|(i, _)| i.running), [false, true, false, false, false]);
    }

    #[test]
    fn steam_dates_belong_to_one_game() {
        let text = "\"AppState\"\n{\n\t\"installdir\"\t\t\"Hades\"\n\t\"LastPlayed\"\t\t\"1798563022\"\n}";
        assert_eq!((last_played(text, "hades"), last_played(text, "SANABI")), (Some(1_798_563_022_000), None));
        assert_eq!(last_played(&text.replace("1798563022", "0"), "Hades"), None);
    }
}
