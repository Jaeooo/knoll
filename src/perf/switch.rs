//! Turns collection on and off. Turning it off undoes everything turning it on created and leaves only the records.
use crate::lang::{tr, trf};
use super::store::folder;
use crate::collect::{CHANGE, powershell_within, run, system32};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs, thread};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject};
use windows::core::HSTRING;

const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
// Not translated, so that the same entry is found after a language change.
const NAME: &str = "Knoll collector";

/// A signal found by name within the signed-in user's session. It exists only while its creator is alive, so it serves both to check that the collector runs and to stop it.
pub struct Signal(HANDLE);

// SAFETY: an event handle can be used from any thread.
unsafe impl Sync for Signal {}

impl Signal {
    /// None if it already exists.
    pub fn create(name: &str) -> Option<Self> {
        // SAFETY: the name lives until the call ends, and the handle we get is closed in Drop.
        unsafe {
            let signal = Self(CreateEventW(None, true, false, &HSTRING::from(name)).ok()?);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(signal)
        }
    }

    fn open(name: &str) -> Option<Self> {
        // SAFETY: same as create.
        unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(name)) }.ok().map(Self)
    }

    pub fn exists(name: &str) -> bool {
        Self::open(name).is_some()
    }

    /// True once the stop signal arrives.
    pub fn wait(&self, time: Duration) -> bool {
        // SAFETY: the handle is valid while self is alive.
        unsafe { WaitForSingleObject(self.0, time.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: closes, once, a handle only this value owns.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn is_on() -> bool {
    Signal::exists(super::COLLECTOR)
}

fn collector() -> Result<PathBuf, String> {
    Ok(folder().ok_or(tr("사용자 폴더를 찾지 못했습니다.", "Could not find the user folder."))?.join("knoll-collector.exe"))
}

/// Runs a copy, so that it keeps running if the downloaded file is moved or deleted.
pub fn turn_on() -> Result<(), String> {
    let (own, copy) = (env::current_exe().map_err(|e| e.to_string())?, collector()?);
    stop()?;
    let _ = fs::create_dir_all(copy.parent().unwrap_or(Path::new("")));
    fs::copy(own, &copy).map_err(|e| trf!("수집기를 복사하지 못했습니다. ({e})", "Could not copy the collector. ({e})"))?;
    let command = format!("\"{}\" --collect", copy.display());
    run(system32("reg.exe"), &["add", RUN, "/v", NAME, "/t", "REG_SZ", "/d", &command, "/f"]).map_err(|_| tr("로그인할 때 실행되도록 등록하지 못했습니다.", "Could not register the collector to start at sign-in."))?;
    // If it was ever turned off in Task Manager, that record remains and blocks it from starting.
    let _ = run(system32("reg.exe"), &["delete", APPROVED, "/v", NAME, "/f"]);
    start(&copy)
}

fn start(copy: &Path) -> Result<(), String> {
    std::process::Command::new(copy).arg("--collect").current_dir(copy.parent().unwrap_or(copy)).spawn().map_err(|e| trf!("수집기를 실행하지 못했습니다. ({e})", "Could not start the collector. ({e})"))?;
    wait_until(is_on).then_some(()).ok_or(tr("수집기가 시작되지 않았습니다.", "The collector did not start.").into())
}

pub fn turn_off() -> Result<(), String> {
    stop()?;
    // This fails if it is already gone, so ignore the result and check whether it remains.
    for key in [RUN, APPROVED] {
        let _ = run(system32("reg.exe"), &["delete", key, "/v", NAME, "/f"]);
    }
    if run(system32("reg.exe"), &["query", RUN, "/v", NAME]).is_ok() {
        return Err(tr("자동 실행 등록을 지우지 못했습니다.", "Could not remove the startup entry.").into());
    }
    let copy = collector()?;
    // After the signal is gone, the file stays locked for a moment until the process ends.
    wait_until(|| !copy.exists() || fs::remove_file(&copy).is_ok()).then_some(()).ok_or(tr("수집기 파일을 지우지 못했습니다.", "Could not delete the collector file.").into())
}

fn stop() -> Result<(), String> {
    if let Some(signal) = Signal::open(super::COLLECTOR) {
        // SAFETY: this is the handle just opened.
        let _ = unsafe { SetEvent(signal.0) };
    }
    wait_until(|| !is_on()).then_some(()).ok_or(tr("수집기가 멈추지 않았습니다.", "The collector did not stop.").into())
}

/// Opening a new version of Knoll also replaces the running collector.
pub fn update() {
    let Ok(copy) = collector() else { return };
    let own = env::current_exe().and_then(fs::read);
    if is_on() && copy.is_file() && own.is_ok_and(|own| fs::read(&copy).is_ok_and(|c| c != own)) {
        let _ = turn_on();
    }
}

fn wait_until(done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > Duration::from_secs(10) {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
    true
}

// ---- Records that need administrator rights

/// Kept in a folder that normal rights cannot change, so that another program cannot alter the script to gain administrator rights.
fn admin_folder() -> PathBuf {
    PathBuf::from(env::var_os("ProgramW6432").or(env::var_os("ProgramFiles")).unwrap_or(r"C:\Program Files".into())).join("Knoll")
}

pub fn hardware_file() -> PathBuf {
    admin_folder().join("hardware.json")
}

pub fn admin_is_on() -> bool {
    admin_folder().join("hardware.ps1").is_file()
}

/// The script to run in the administrator window. The folder comes from Windows, not from an environment variable that could be swapped.
fn admin_script(on: bool) -> String {
    let head = "$ErrorActionPreference = 'Stop'\n$env:PSModulePath = \"$PSHOME\\Modules\"\n$d = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Knoll'\n";
    let body = if on {
        let script = STANDARD.encode(include_str!("../windows_hardware.ps1").replace('\r', ""));
        format!(
            r#"$null = New-Item -ItemType Directory -Force $d
[IO.File]::WriteAllBytes("$d\hardware.ps1", [Convert]::FromBase64String('{script}'))
$a = New-ScheduledTaskAction -Execute "$PSHOME\powershell.exe" -Argument "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File `"$d\hardware.ps1`""
$t = @((New-ScheduledTaskTrigger -AtStartup), (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Hours 1)))
$t[0].Delay = 'PT5M'
$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
$null = Register-ScheduledTask -TaskName 'Knoll hardware' -Action $a -Trigger $t -Settings $s -User 'S-1-5-18' -RunLevel Highest -Force
Start-ScheduledTask -TaskName 'Knoll hardware'"#
        )
    } else {
        r#"Get-ScheduledTask | Where-Object { $_.TaskName -eq 'Knoll hardware' -and $_.TaskPath -eq '\' } | ForEach-Object { $_ | Stop-ScheduledTask; $_ | Unregister-ScheduledTask -Confirm:$false }
'hardware.ps1', 'hardware.json', 'hardware.tmp' | ForEach-Object { if (Test-Path "$d\$_") { Remove-Item "$d\$_" -Force } }
if ((Test-Path $d) -and -not (Get-ChildItem $d -Force)) { Remove-Item $d }"#
            .into()
    };
    format!("{head}{body}\n")
}

/// Shows the Windows approval window once.
pub fn admin(on: bool) -> Result<(), String> {
    let utf16: Vec<u8> = admin_script(on).encode_utf16().flat_map(u16::to_le_bytes).collect();
    let outer = format!(
        "try {{ $p = Start-Process \"$PSHOME\\powershell.exe\" -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList '-NoProfile -NonInteractive -EncodedCommand {}'; $p.ExitCode }} catch {{ -1 }}",
        STANDARD.encode(utf16)
    );
    match powershell_within(CHANGE, &outer)?.as_i64() {
        Some(0) if admin_is_on() == on => Ok(()),
        Some(-1) => Err(tr("관리자 승인을 받지 못해 아무것도 바꾸지 않았습니다.", "Administrator approval was not given, so nothing was changed.").into()),
        _ => Err(tr("관리자 권한으로 설정하지 못했습니다.", "The administrator setup failed.").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::powershell;

    #[test]
    fn signal_stops_and_disappears() {
        let name = format!("Local\\KnollTest{}", std::process::id());
        let signal = Signal::create(&name).unwrap();
        assert!(Signal::exists(&name) && Signal::create(&name).is_none() && !signal.wait(Duration::ZERO));
        // SAFETY: this is the handle just opened.
        unsafe { SetEvent(Signal::open(&name).unwrap().0) }.unwrap();
        assert!(signal.wait(Duration::ZERO));
        drop(signal);
        assert!(!Signal::exists(&name));
    }

    /// Finds syntax errors before asking for rights. Does not run the script.
    #[test]
    fn admin_scripts_parse() {
        for script in [admin_script(true), admin_script(false), include_str!("../windows_hardware.ps1").into()] {
            let text = STANDARD.encode(script);
            let check = format!("$e = $null; $null = [Management.Automation.Language.Parser]::ParseInput([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{text}')), [ref]$null, [ref]$e); @($e).Count");
            assert_eq!(powershell(&check).unwrap(), 0);
        }
    }
}
