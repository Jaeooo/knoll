//! 항목을 정리하는 동작. 화면은 번호만 보내고, 무엇을 할지는 목록을 읽을 때 여기서 정해 둔 것만 쓴다.
use crate::lang::{tr, trf};
use crate::collect::{CHANGE, tool_within};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, path::PathBuf};

#[derive(Serialize, Clone, Debug)]
pub struct Action {
    /// 다시 쓰지 않는 번호라서, 새로 읽기 전의 화면이 다른 항목을 건드릴 수 없다.
    pub id: u64,
    pub label: &'static str,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Serialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Kind {
    /// 폴더를 휴지통으로 옮긴다.
    Trash { path: PathBuf },
    /// 정션이나 심볼릭 링크만 지우고 원본은 둔다.
    Unlink { paths: Vec<PathBuf> },
    /// 설치한 도구의 명령을 실행한다.
    Run { program: &'static str, args: Vec<String> },
    /// 앱이 등록해 둔 제거 프로그램이나 Windows 설정을 연다. 인수에는 비밀이 있을 수 있어 화면에 보내지 않는다.
    #[cfg(windows)]
    Uninstall {
        path: String,
        #[serde(skip)]
        args: String,
    },
}

impl Action {
    pub fn new(label: &'static str, kind: Kind) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), label, kind }
    }

    /// 이름이 명령의 옵션이나 셸 문법으로 읽힐 수 있으면 동작을 만들지 않는다.
    pub fn run(label: &'static str, program: &'static str, before: &[&str], name: &str) -> Option<Self> {
        let safe = !name.is_empty()
            && !name.starts_with('-')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || "@/._-".contains(c));
        safe.then(|| {
            let args = before.iter().copied().chain([name]).map(String::from).collect();
            Self::new(label, Kind::Run { program, args })
        })
    }

    pub fn execute(&self) -> Result<(), String> {
        match &self.kind {
            Kind::Trash { path } => {
                // 목록을 읽은 뒤 링크로 바뀌었다면 원본을 지우게 되므로 멈춘다.
                let kind = fs::symlink_metadata(path).map_err(|_| tr("이미 없는 폴더입니다.", "This folder no longer exists."))?;
                if !kind.is_dir() || kind.is_symlink() {
                    return Err(tr("목록을 읽은 뒤 폴더가 바뀌었습니다. 다시 읽어 주세요.", "The folder changed after the list was read. Please refresh.").into());
                }
                #[cfg(not(target_os = "macos"))]
                let moved = trash::delete(path);
                #[cfg(target_os = "macos")]
                let moved = {
                    use trash::macos::{DeleteMethod, TrashContextExtMacos};
                    // 기본값은 Finder를 조종하는 권한을 따로 받아야 한다.
                    let mut bin = trash::TrashContext::default();
                    bin.set_delete_method(DeleteMethod::NsFileManager);
                    bin.delete(path)
                };
                let bin = if cfg!(target_os = "macos") { "Trash" } else { "Recycle Bin" };
                moved.map_err(|e| trf!("휴지통으로 옮기지 못했습니다. 사용 중인 파일이 있는지 확인해 주세요. ({e})", "Could not move it to the {bin}. Check whether any of its files are in use. ({e})"))
            }
            Kind::Unlink { paths } => {
                if !paths.iter().all(|p| p.is_symlink()) {
                    return Err(tr("목록을 읽은 뒤 연결이 바뀌었습니다. 다시 읽어 주세요.", "The link changed after the list was read. Please refresh.").into());
                }
                for path in paths {
                    // Windows의 폴더 링크는 remove_dir로 지운다. 비어 있지 않은 진짜 폴더는 지우지 못하는 함수다.
                    let removed = if cfg!(windows) { fs::remove_dir(path) } else { fs::remove_file(path) };
                    removed.map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            #[cfg(windows)]
            Kind::Uninstall { path, args } => crate::native::open(path, args),
            Kind::Run { program, args } => {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                // Windows 명령의 오류는 UTF-8이 아니라 글자가 깨진다.
                let windows = ["reg", "schtasks"].contains(program);
                #[cfg(windows)]
                let built_in = windows.then(|| crate::collect::run(crate::collect::system32(&format!("{program}.exe")), &args));
                #[cfg(not(windows))]
                let built_in = None;
                let result = built_in.or_else(|| tool_within(CHANGE, program, &args)).unwrap_or_else(|| Err(trf!("{program} 명령을 찾을 수 없습니다.", "Could not find the {program} command.")));
                result.map(|_| ()).map_err(|e| if windows { tr("Windows가 변경을 거부했습니다. 관리자 권한이 필요한 항목일 수 있습니다.", "Windows refused the change. This item may need administrator rights.").into() } else { e })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_names_that_read_as_options_or_shell() {
        let run = |name| Action::run("제거", "npm", &["uninstall", "-g"], name).is_some();
        assert!(run("@scope/pkg") && run("a.b_c-1"));
        assert!(!run("--force") && !run("a & del") && !run("a%PATH%") && !run(""));
    }

    #[test]
    fn unlink_keeps_the_original_and_refuses_real_folders() {
        let root = std::env::temp_dir().join(format!("knoll-unlink-{}", std::process::id()));
        let (original, link) = (root.join("original"), root.join("link"));
        fs::create_dir_all(&original).unwrap();
        fs::write(original.join("SKILL.md"), "내용").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&original, &link).unwrap();
        #[cfg(windows)]
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&original).output().unwrap();
        #[cfg(windows)]
        assert!(made.status.success());
        let unlink = |p: &PathBuf| Action::new("", Kind::Unlink { paths: vec![p.clone()] }).execute();
        let trash_link = Action::new("", Kind::Trash { path: link.clone() }).execute();
        assert!(trash_link.is_err() && link.exists());
        assert!(unlink(&original).is_err());
        assert!(unlink(&link).is_ok());
        assert!(!link.exists() && original.join("SKILL.md").exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
