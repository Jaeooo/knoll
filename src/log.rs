//! Writes unexpected errors to knoll.log in the Knoll folder. Nothing is sent out.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs, panic};

const LIMIT: u64 = 256 * 1024;

/// Where Knoll keeps its files on this PC
pub fn folder() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return env::home_dir().map(|h| h.join("Library/Application Support/Knoll"));
    #[cfg(not(target_os = "macos"))]
    env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("Knoll"))
}

pub fn start() {
    let Some(folder) = folder() else { return };
    panic::set_hook(Box::new(move |info| write(&folder, &info.to_string())));
}

fn write(folder: &Path, text: &str) {
    let (file, seconds) = (folder.join("knoll.log"), SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
    let _ = fs::create_dir_all(folder);
    // Keep only one earlier log, so that a repeating error cannot make it grow forever.
    if fs::metadata(&file).is_ok_and(|m| m.len() > LIMIT) {
        let _ = fs::rename(&file, folder.join("knoll.old.log"));
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(file, "[{seconds}] {} {text}", env!("CARGO_PKG_VERSION"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_records_are_replaced_when_the_file_is_full() {
        let folder = env::temp_dir().join(format!("knoll-log-{}", std::process::id()));
        write(&folder, &"가".repeat(LIMIT as usize));
        write(&folder, "다음");
        let (new, old) = (fs::read_to_string(folder.join("knoll.log")).unwrap(), folder.join("knoll.old.log").exists());
        fs::remove_dir_all(&folder).unwrap();
        assert!(old && new.lines().count() == 1 && new.contains("다음"));
    }
}
