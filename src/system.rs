//! Startup entries, open ports and environment variables. Read on Windows only.
use crate::lang::{tr, trf};
use crate::actions::{Action, Kind};
use crate::collect::{Item, string};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

#[derive(Default)]
pub struct System {
    pub startup: Vec<Item>,
    pub ports: Vec<Item>,
    pub env: Vec<Item>,
}

const APPROVED: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

pub fn system() -> Result<System, String> {
    let found = crate::native::system();
    let list = |key: &str| found[key].as_array().cloned().unwrap_or_default();
    let icons = crate::icons::Icons::new();
    let item = |value: &Value, source: &str| {
        let path = string(&value["path"]).replace('/', r"\");
        let icon = icons.file_icon(&path).unwrap_or_default();
        Item { name: string(&value["name"]), detail: string(&value["detail"]), icon, missing: is_gone(&path), path, source: source.into(), ..Default::default() }
    };

    let mut startup = vec![];
    for value in list("startup") {
        let state = value["state"].as_u64().unwrap_or(2) as u8;
        let off = is_off(state);
        let mine = value["mine"] == true;
        let mut entry = Item { off, ..item(&value, tr("시작 프로그램", "Startup program")) };
        entry.actions.extend(mine.then(|| toggle_startup(&string(&value["list"]), &entry.name, state)).flatten());
        entry.note = if mine { "" } else { tr("모든 사용자에게 적용되어 관리자 권한이 필요합니다. 작업 관리자의 시작 앱에서 켜고 끌 수 있습니다.", "This applies to all users and needs administrator rights. Change it under Startup apps in Task Manager.") };
        entry.name = entry.name.trim_end_matches(".lnk").into();
        // Registered names such as "Talk" are often hard to recognize, so put the name the program gives itself first.
        if !entry.detail.is_empty() {
            std::mem::swap(&mut entry.name, &mut entry.detail);
        }
        if entry.name == entry.detail {
            entry.detail.clear();
        }
        startup.push(entry);
    }
    startup.extend(list("storeStartup").iter().map(|value| Item {
        off: value["on"] == false,
        note: tr("Windows 설정의 앱 > 시작 프로그램에서 켜고 끌 수 있습니다.", "Change this in Windows Settings under Apps > Startup."),
        ..item(value, tr("Store 앱", "Store app"))
    }));
    for value in list("tasks") {
        let off = value["on"] == false;
        let mine = value["mine"] == true;
        let mut entry = Item { off, version: triggers(&value["triggers"]), ..item(&value, tr("예약 작업", "Scheduled task")) };
        entry.actions.extend(mine.then(|| toggle_task(&string(&value["id"]), off)).flatten());
        // Names of per-user tasks end with a long account ID.
        entry.name = entry.name.split("-S-1-").next().unwrap_or_default().into();
        entry.note = if mine { "" } else { tr("관리자 권한으로 만든 작업입니다. Windows의 작업 스케줄러에서 켜고 끌 수 있습니다.", "This task was created with administrator rights. Change it in Windows Task Scheduler.") };
        startup.push(entry);
    }
    startup.extend(list("services").iter().map(|value| Item {
        version: if value["running"] == true { tr("실행 중", "Running") } else { tr("멈춤", "Stopped") }.into(),
        note: tr("서비스를 바꾸려면 관리자 권한이 필요하고 다른 프로그램이 멈출 수 있어 조회만 합니다.", "Changing a service needs administrator rights and can break other programs, so it is view only."),
        ..item(value, tr("서비스", "Service"))
    }));

    // Groups on the page follow the list order, so put entries whose file is missing at the top.
    startup.sort_by_key(|i| !i.missing);

    let mut ports: Vec<Item> = list("ports")
        .iter()
        .map(|value| {
            let open = value["open"] == true;
            let numbers: Vec<String> = value["ports"].as_array().into_iter().flatten().map(Value::to_string).collect();
            let script = string(&value["script"]);
            let base = item(value, if open { tr("다른 기기에서도 접속 가능", "Open to other devices") } else { tr("이 PC에서만 접속", "This PC only") });
            Item {
                version: numbers.join(", "),
                detail: if script.is_empty() { base.detail.clone() } else { script },
                date: value["started"].clone(),
                note: if open { tr("모든 네트워크의 접속을 기다리는 포트가 있습니다. 실제 접속은 방화벽이 막고 있을 수 있습니다.", "At least one port accepts connections from any network. Your firewall may still block them.") } else { "" },
                ..base
            }
        })
        .collect();
    ports.sort_by_key(|p| p.source.starts_with(tr("이 PC", "This PC")));

    let scope = |value: &Value| if value["scope"] == "user" { tr("사용자", "User") } else { tr("시스템", "System") };
    let mut seen = HashSet::new();
    let folders = list("folders").into_iter().map(|value| {
        let path = string(&value["path"]);
        let repeated = !seen.insert(path.trim_end_matches('\\').to_lowercase());
        let state = if !Path::new(&path).is_dir() { tr("없는 폴더", "Missing folder") } else if repeated { tr("중복", "Duplicate") } else { "" };
        Item { name: path.clone(), version: state.into(), source: format!("PATH ({})", scope(&value)), path, ..Default::default() }
    });
    let mut env: Vec<Item> = folders.collect();
    env.extend(list("variables").iter().map(|value| Item {
        name: string(&value["name"]),
        source: trf!("{} 변수", "{} variable", scope(value)),
        note: tr("값에는 API 키 같은 비밀이 들어 있을 수 있어 읽지 않습니다.", "Values can hold secrets such as API keys, so Knoll does not read them."),
        ..Default::default()
    }));
    Ok(System { startup, ports, env })
}

/// If the first byte of the value Task Manager leaves is odd, the entry is off.
fn is_off(state: u8) -> bool {
    state % 2 == 1
}

/// True only when the file is certainly missing. Unplugged drives, network paths and folders we may not read do not count as deleted.
fn is_gone(path: &str) -> bool {
    let drive = path.get(..3).filter(|d| d.as_bytes()[0].is_ascii_alphabetic() && d.ends_with(r":\"));
    let not_found = std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    not_found && drive.is_some_and(|d| std::fs::read_dir(d).is_ok())
}

/// Writes only on or off, in the same place as Task Manager. The program's own entry is not deleted.
fn toggle_startup(list: &str, name: &str, state: u8) -> Option<Action> {
    let data = format!("{}{}", if is_off(state) { "02" } else { "03" }, "0".repeat(22));
    let key = format!(r"{APPROVED}\{list}");
    windows_action(is_off(state), "reg", name, ["add", &key, "/v", name, "/t", "REG_BINARY", "/d", &data, "/f"].to_vec())
}

fn toggle_task(id: &str, off: bool) -> Option<Action> {
    windows_action(off, "schtasks", id, vec!["/Change", "/TN", id, if off { "/ENABLE" } else { "/DISABLE" }])
}

/// Creates no action if the name could be read as a command option or break the quoting.
fn windows_action(off: bool, program: &'static str, name: &str, args: Vec<&str>) -> Option<Action> {
    let safe = !name.is_empty() && !name.starts_with(['/', '-']) && !name.contains(|c: char| c == '"' || c.is_control());
    let args = args.into_iter().map(String::from).collect();
    safe.then(|| Action::new(if off { tr("켜기", "Turn on") } else { tr("끄기", "Turn off") }, Kind::Run { program, args }))
}

fn triggers(value: &Value) -> String {
    let mut names: Vec<&str> = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|t| match t {
            "logon" => tr("로그인할 때", "At sign-in"),
            "boot" => tr("부팅할 때", "At startup"),
            "session" => tr("잠금이 바뀔 때", "On lock or unlock"),
            "daily" => tr("매일", "Daily"),
            "weekly" => tr("매주", "Weekly"),
            "time" => tr("정한 시각", "At a set time"),
            _ => tr("그 밖의 조건", "Other trigger"),
        })
        .collect();
    names.dedup();
    if names.is_empty() { tr("직접 실행", "Run manually").into() } else { names.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_known_to_be_deleted_are_gone() {
        let here = std::env::current_exe().unwrap().display().to_string();
        assert!(!is_gone(&here) && is_gone(&format!("{here}.gone")) && is_gone(&format!(r"{here}.gone\x.exe")));
        let unplugged = ('D'..='Z').map(|d| format!(r"{d}:\")).find(|d| !std::path::Path::new(d).exists()).unwrap();
        for path in ["", "x.exe", "한글.exe", r"\\knoll.invalid\a\x.exe", &format!("{unplugged}x.exe")] {
            assert!(!is_gone(path), "{path}");
        }
    }

    #[test]
    fn startup_toggle_writes_the_opposite_state() {
        let data = |state| match toggle_startup("Run", "Steam", state).unwrap() {
            Action { label, kind: Kind::Run { args, .. }, .. } => (label, args[7].clone()),
            _ => unreachable!(),
        };
        assert_eq!(data(2), ("끄기", format!("03{}", "0".repeat(22))));
        assert_eq!(data(1), ("켜기", format!("02{}", "0".repeat(22))));
        assert_eq!((data(3).0, data(4).0), ("켜기", "끄기"));
        assert!(toggle_startup("Run", "/f", 2).is_none() && toggle_task("a\" /DELETE", true).is_none());
    }
}
