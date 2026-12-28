//! 창 없이 도는 수집기. 1분마다 상태를 적고, 하루 한 번 쉬는 시간에 속도를 재고, 나빠지면 알린다.
use crate::lang::{tr, trf};
use super::bench::{self, PLAN};
use super::sample::{CPU, Counters, Processes, busiest};
use super::store::{pick, Store, folder, now};
use super::switch::{Signal, hardware_file};
use crate::collect::{caches, folder_size, powershell, string};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{env, thread};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::{NIF_ICON, NIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState, Shell_NotifyIconW};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, IDI_WARNING, LoadIconW, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::core::w;

const DAY: i64 = 86_400;
const IDLE: Duration = Duration::from_secs(600);
/// 로그인 직후에는 다른 프로그램도 바쁘므로 무거운 일을 미룬다.
const SETTLE: i64 = 300;

/// `interval`은 시험할 때만 줄인다.
pub fn run(interval: Duration) {
    let Some(running) = Signal::create(super::COLLECTOR) else { return };
    let Some(folder) = folder() else { return };
    let Ok(mut store) = Store::open(&folder) else { return };
    // SAFETY: 자기 프로세스의 우선순위만 낮춘다.
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) };
    let Some(mut counters) = Counters::new() else { return };
    let mut processes = Processes::new();
    let mut read_at = SystemTime::now();
    // 처음 켰을 때는 지난 기록을 바로 보여 준다.
    let mut history_at = if store.meta("history").is_some() { now() + SETTLE } else { 0 };
    let mut summary_at = 0;
    loop {
        if now() >= summary_at {
            summary_at = now() + 3600;
            let _ = store.read_hardware(&hardware_file()).and_then(|()| store.summarize());
            alert(&store);
        }
        if now() >= history_at {
            history_at = now() + DAY / 4;
            let folder = folder.clone();
            // 끌 때 기다리지 않도록 따로 돌린다. 도중에 끝나면 다음에 다시 읽는다.
            thread::spawn(move || history(&folder));
        }
        if running.wait(interval) {
            return;
        }
        let battery = on_battery();
        let (sample, found) = (counters.sample(battery), processes.read());
        let elapsed = read_at.elapsed().unwrap_or_default();
        read_at = SystemTime::now();
        // 절전에서 깨어났거나 속도를 재던 구간은 평소 값이 아니다.
        if elapsed > interval.mul_f32(1.5) || Signal::exists(super::BENCH) {
            continue;
        }
        let _ = store.add_sample(now(), &sample, &busiest(found));
        let quiet = store.recent_cpu(5).is_some_and(|c| c < 20.0) && sample[CPU].is_some_and(|c| c < 20.0) && sample[11].is_none_or(|p| p < 30.0);
        if quiet && !battery && idle() >= IDLE && !full_screen() && !store.benched_today() {
            let _ = measure(&store, &folder, &|| running.wait(Duration::ZERO) || idle() < Duration::from_secs(5));
            // 재는 동안의 값을 버리고 다시 시작한다.
            (_, _) = (counters.read(), processes.read());
            read_at = SystemTime::now();
        }
    }
}

/// 속도를 재서 저장한다. 다른 곳에서 재고 있거나 멈췄으면 까닭을 돌려준다.
pub fn measure(store: &Store, folder: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    let _measuring = Signal::create(super::BENCH).ok_or(tr("이미 측정하고 있습니다.", "A measurement is already running."))?;
    let mut counters = Counters::new().ok_or(tr("Windows 성능 카운터를 읽지 못했습니다.", "Could not read Windows performance counters."))?;
    thread::sleep(Duration::from_secs(3));
    let load = counters.read()[CPU].unwrap_or(100.0);
    let score = bench::run(&PLAN, folder, stop).ok_or(tr("측정을 멈췄습니다.", "The measurement was stopped."))?;
    store.add_bench(load, &score).map_err(|e| e.to_string())
}

/// 마지막 키보드나 마우스 입력에서 지난 시간
fn idle() -> Duration {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: 크기를 채운 구조체를 넘긴다.
    let read = unsafe { GetLastInputInfo(&mut last) }.as_bool();
    // SAFETY: 인수가 없다. 49일마다 0으로 돌아가므로 wrapping_sub로 뺀다.
    if read { Duration::from_millis(unsafe { GetTickCount() }.wrapping_sub(last.dwTime).into()) } else { Duration::ZERO }
}

fn on_battery() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: 나가는 포인터는 살아 있는 변수이다.
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == 0
}

/// 게임 패드로 하는 게임이나 영상은 입력이 없어도 쓰는 중이다. 화면이 잠긴 것은 자리를 비운 것이라 막지 않는다.
fn full_screen() -> bool {
    // SAFETY: 인수가 없다.
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| [QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN].contains(&s))
}

/// Windows가 남긴 기록에서 새 사건을 가져오고, 하루 한 번 설치된 것이 바뀌었는지 본다.
fn history(folder: &Path) {
    let Ok(mut store) = Store::open(folder) else { return };
    let started = now();
    // 겹치게 읽어도 같은 사건은 한 번만 저장된다.
    let since = store.meta("history").map_or(started - 180 * DAY, |t| t - DAY);
    let Ok(found) = powershell(&format!("$since = {since}\n{}", include_str!("../windows_perf.ps1"))) else { return };
    for event in list(&found["events"]) {
        let (kind, name) = (string(&event["kind"]), string(&event["name"]));
        // 백신 정의와 Store 앱은 거의 매일 바뀌어 다른 변경을 가린다.
        if !(kind == "update" && (name.contains("KB2267602") || is_store_update(&name))) {
            let _ = store.add_event(event["at"].as_i64().unwrap_or(started), &kind, &name, "");
        }
    }
    for point in list(&found["stability"]) {
        if let (Some(at), Some(value)) = (point["at"].as_i64(), point["value"].as_f64()) {
            // list가 시각순으로 주므로 그날의 마지막 값이 남는다.
            let _ = store.add_stability(at, value);
        }
    }
    if store.meta("snapshot").is_none_or(|t| started - t > DAY - 3600) {
        for kind in ["windows", "power"] {
            let _ = store.snapshot(kind, &versions(&found[kind]));
        }
        let _ = store.snapshot("driver", &versions(&found["drivers"]));
        let _ = store.snapshot("app", &versions(&crate::native::apps()["desktop"]));
        let state = |v: &Value| if v["state"].as_u64().unwrap_or(2) % 2 == 1 { "off" } else { "on" };
        let startup = crate::native::system()["startup"].as_array().into_iter().flatten().map(|v| (string(&v["name"]), state(v).into())).collect();
        let _ = store.snapshot("startup", &startup);
        for cache in caches(&env::home_dir().unwrap_or_default()) {
            if let Some(size) = folder_size(&PathBuf::from(&cache.path), &Default::default()) {
                let _ = store.folder_size(&cache.name, size);
            }
        }
        let _ = store.set_meta("snapshot", Some(started));
    }
    let _ = store.set_meta("history", Some(started));
    let _ = store.summarize();
}

fn list(value: &Value) -> Vec<Value> {
    let mut items = value.as_array().cloned().unwrap_or_default();
    items.sort_by_key(|v| v["at"].as_i64());
    items
}

/// 이름이 같은 것이 여러 개이면 버전을 모두 적는다.
fn versions(value: &Value) -> BTreeMap<String, String> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in list(value) {
        found.entry(string(&item["name"])).or_default().push(string(&item["version"]));
    }
    let join = |mut versions: Vec<String>| {
        versions.sort();
        versions.dedup();
        versions.join(", ")
    };
    found.into_iter().map(|(name, versions)| (name, join(versions))).collect()
}

/// "9PPFK9B2FP5M-Facebook.Muse"처럼 제품 번호로 시작한다.
fn is_store_update(name: &str) -> bool {
    name.split_once('-').is_some_and(|(id, _)| id.len() == 12 && id.starts_with('9') && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
}

/// 항목마다 나빠졌을 때 한 번만 알리고, 나아지면 다음에 다시 알릴 수 있게 한다.
fn alert(store: &Store) {
    let mut worse = vec![];
    for (metric, verdict, _) in store.verdicts().unwrap_or_default() {
        let key = format!("alert:{}", metric.id);
        match (verdict.state, store.meta(&key)) {
            ("bad", None) => {
                worse.push(pick(metric.label));
                let _ = store.set_meta(&key, Some(now()));
            }
            ("good", Some(_)) => drop(store.set_meta(&key, None)),
            _ => {}
        }
    }
    if !worse.is_empty() {
        let text = trf!("평소보다 나빠진 항목: {}. Knoll의 성능 화면에서 그 무렵 바뀐 것을 볼 수 있습니다.", "Worse than usual: {}. Open Performance in Knoll to see what changed around then.", worse.join(", "));
        thread::spawn(move || notify(tr("PC 성능이 나빠졌습니다", "Your PC has slowed down"), &text));
    }
}

/// 알림 영역의 아이콘으로 알린다. 아이콘은 알림이 떠 있는 동안만 둔다.
fn notify(title: &str, text: &str) -> bool {
    // SAFETY: 메시지 전용 창과 아이콘을 이 함수 안에서 만들고 지운다. 문자열은 배열 길이에 맞춰 자르고 끝을 0으로 남긴다.
    unsafe {
        let Ok(window) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Knoll"), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) else { return false };
        let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uFlags: NIF_INFO | NIF_ICON, dwInfoFlags: NIIF_WARNING, ..Default::default() };
        data.hIcon = LoadIconW(None, IDI_WARNING).unwrap_or_default();
        let copy = |to: &mut [u16], text: &str| {
            let end = to.len() - 1;
            to[..end].iter_mut().zip(text.encode_utf16()).for_each(|(a, b)| *a = b);
        };
        copy(&mut data.szInfoTitle, title);
        copy(&mut data.szInfo, text);
        let shown = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
        thread::sleep(Duration::from_secs(15));
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        let _ = DestroyWindow(window);
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 알림이 뜨므로 직접 부를 때만 실행한다.
    #[test]
    #[ignore]
    fn shows_a_notification() {
        assert!(notify("Knoll 알림 시험", "무시해도 되는 시험 알림입니다."));
    }

    #[test]
    fn store_updates_are_told_apart_from_windows_updates() {
        assert!(is_store_update("9PPFK9B2FP5M-Facebook.Muse"));
        assert!(!is_store_update("2026-12 누적 업데이트(KB5071234)") && !is_store_update("AMD - Display - 32.0.1"));
    }
}
