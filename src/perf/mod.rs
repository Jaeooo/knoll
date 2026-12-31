//! The performance screen. Reads what the collector recorded and shows what got worse and what changed around then.
mod bench;
mod collector;
mod judge;
mod moment;
pub mod sample;
mod store;
mod switch;

pub use collector::run as collect;
use crate::lang::{tr, trf};
use serde_json::{Value, json};
use store::Store;
pub use switch::update;

const COLLECTOR: &str = r"Local\KnollCollector";
const BENCH: &str = r"Local\KnollBench";

/// The page can ask only for what is listed here.
pub fn command(name: &str) -> Result<(), String> {
    // Requests to turn on collection or change the interval carry the chosen interval.
    if let Some((name, step)) = name.split_once(':') {
        let step = step.parse().ok().filter(|s| store::STEPS.contains(s)).ok_or(tr("알 수 없는 명령입니다.", "Unknown command."))?;
        return match name {
            "on" => switch::turn_on().and_then(|()| keep(step)),
            "step" => keep(step),
            _ => Err(tr("알 수 없는 명령입니다.", "Unknown command.").into()),
        };
    }
    match name {
        "off" => switch::turn_off(),
        "admin-on" => switch::admin(true),
        "admin-off" => switch::admin(false),
        "measure" => {
            let folder = store::folder().ok_or(tr("사용자 폴더를 찾지 못했습니다.", "Could not find the user folder."))?;
            collector::measure(&Store::open(&folder).map_err(|e| e.to_string())?, &folder, &|| false)
        }
        "clear" => clear(),
        "mark" => {
            let folder = store::folder().ok_or(tr("사용자 폴더를 찾지 못했습니다.", "Could not find the user folder."))?;
            Store::open(&folder).and_then(|s| s.mark()).map(drop).map_err(|e| e.to_string())
        }
        _ => Err(tr("알 수 없는 명령입니다.", "Unknown command.").into()),
    }
}

/// Undoes everything registered on this PC when it was turned on. Records are kept.
pub fn remove() -> Result<(), String> {
    if switch::admin_is_on() {
        switch::admin(false)?;
    }
    switch::turn_off()
}

/// Hourly values of one day. null if there is no record.
pub fn hours(day: i64) -> Value {
    if files().is_empty() {
        return Value::Null;
    }
    store::folder().and_then(|f| Store::open(&f).and_then(|s| s.hours_of(day)).ok()).unwrap_or_default()
}

/// The records around one moment. null if there are none.
pub fn moment(at: i64) -> Value {
    if files().is_empty() {
        return Value::Null;
    }
    store::folder().and_then(|f| Store::open(&f).and_then(|s| s.moment(at)).ok()).unwrap_or_default()
}

/// Sets the interval for long-term records and applies it right away.
fn keep(step: i64) -> Result<(), String> {
    let folder = store::folder().ok_or(tr("사용자 폴더를 찾지 못했습니다.", "Could not find the user folder."))?;
    let set = Store::open(&folder).and_then(|mut store| {
        store.set_meta("step", Some(step))?;
        store.summarize()
    });
    set.map_err(|e| e.to_string())
}

/// Moves the records to the trash. The file is locked during collection, so turn it off first.
fn clear() -> Result<(), String> {
    if switch::is_on() {
        return Err(tr("수집을 끈 뒤에 지울 수 있습니다.", "Turn off collection before deleting the history.").into());
    }
    let files = files();
    trash::delete_all(files).map_err(|e| trf!("휴지통으로 옮기지 못했습니다. ({e})", "Could not move it to the Recycle Bin. ({e})"))
}

fn files() -> Vec<std::path::PathBuf> {
    let Some(folder) = store::folder() else { return vec![] };
    ["perf.db", "perf.db-wal", "perf.db-shm"].map(|f| folder.join(f)).into_iter().filter(|f| f.is_file()).collect()
}

pub fn view() -> Value {
    let measure = || files().iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum::<u64>();
    let size = measure();
    let (on, admin) = (switch::is_on(), switch::admin_is_on());
    let mut view = json!({ "on": on, "admin": admin, "size": size, "measuring": switch::Signal::exists(BENCH) });
    // Create no file on a PC where it was never turned on.
    if let Some(folder) = store::folder().filter(|_| size > 0) {
        let read = Store::open(&folder).and_then(|mut store| {
            store.read_hardware(&switch::hardware_file())?;
            store.summarize()?;
            store.view()
        });
        view["size"] = measure().into();
        match read {
            Ok(Value::Object(found)) => view.as_object_mut().expect("the object was created above").extend(found),
            Ok(_) => {}
            Err(e) => view["error"] = e.to_string().into(),
        }
    }
    view
}
