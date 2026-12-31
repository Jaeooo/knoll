//! Actions that clean up items. The page sends only a number; what it does is fixed here when the list is read.
use crate::lang::{tr, trf};
use crate::collect::{CHANGE, tool_within};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, path::PathBuf};

#[derive(Serialize, Clone, Debug)]
pub struct Action {
    /// Numbers are never reused, so a page from before a reload cannot touch a different item.
    pub id: u64,
    pub label: &'static str,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Serialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Kind {
    /// Moves a folder to the trash.
    Trash { path: PathBuf },
    /// Removes only the junction or symbolic link and keeps the original.
    Unlink { paths: Vec<PathBuf> },
    /// Runs a command of the tool that installed the item.
    Run { program: &'static str, args: Vec<String> },
    /// Opens the uninstaller the app registered, or Windows Settings. Arguments may hold secrets, so they are not sent to the page.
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

    /// Creates no action if the name could be read as a command option or shell syntax.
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
                // If it became a link after the list was read, this would delete the original, so stop.
                let kind = fs::symlink_metadata(path).map_err(|_| tr("이미 없는 폴더입니다.", "This folder no longer exists."))?;
                if !kind.is_dir() || kind.is_symlink() {
                    return Err(tr("목록을 읽은 뒤 폴더가 바뀌었습니다. 다시 읽어 주세요.", "The folder changed after the list was read. Please refresh.").into());
                }
                #[cfg(not(target_os = "macos"))]
                let moved = trash::delete(path);
                #[cfg(target_os = "macos")]
                let moved = {
                    use trash::macos::{DeleteMethod, TrashContextExtMacos};
                    // The default method needs a separate permission to control Finder.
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
                    // Folder links on Windows are removed with remove_dir, which cannot delete a real folder that is not empty.
                    let removed = if cfg!(windows) { fs::remove_dir(path) } else { fs::remove_file(path) };
                    removed.map_err(|e| e.to_string())?;
                }
                Ok(())
            }
            #[cfg(windows)]
            Kind::Uninstall { path, args } => crate::native::open(path, args),
            Kind::Run { program, args } => {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                // Errors from Windows commands are not UTF-8, so the text comes out garbled.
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
