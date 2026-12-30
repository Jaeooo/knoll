//! 예기치 않은 오류를 Knoll 폴더의 knoll.log에 남긴다. 외부로 보내지 않는다.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs, panic};

const LIMIT: u64 = 256 * 1024;

/// Knoll이 이 PC에 남기는 파일의 자리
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
    // 같은 오류가 되풀이돼도 끝없이 커지지 않게 앞선 기록 하나만 남긴다.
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
