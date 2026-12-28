//! 수집을 켜고 끄는 일. 끄면 켤 때 만든 것을 모두 되돌리고 모아 둔 기록만 남긴다.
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
// 언어를 바꿔도 같은 등록을 찾도록 번역하지 않는다.
const NAME: &str = "Knoll collector";

/// 로그인한 사용자 안에서 이름으로 찾는 신호. 만든 쪽이 살아 있는 동안만 있으므로 실행 중인지 확인하고 멈추게 하는 데 함께 쓴다.
pub struct Signal(HANDLE);

// SAFETY: 이벤트 핸들은 어느 스레드에서나 쓸 수 있다.
unsafe impl Sync for Signal {}

impl Signal {
    /// 이미 있으면 None이다.
    pub fn create(name: &str) -> Option<Self> {
        // SAFETY: 이름은 호출이 끝날 때까지 살아 있고, 얻은 핸들은 Drop에서 닫는다.
        unsafe {
            let signal = Self(CreateEventW(None, true, false, &HSTRING::from(name)).ok()?);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(signal)
        }
    }

    fn open(name: &str) -> Option<Self> {
        // SAFETY: create와 같다.
        unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &HSTRING::from(name)) }.ok().map(Self)
    }

    pub fn exists(name: &str) -> bool {
        Self::open(name).is_some()
    }

    /// 멈추라는 신호가 오면 참이다.
    pub fn wait(&self, time: Duration) -> bool {
        // SAFETY: 핸들은 self가 살아 있는 동안 유효하다.
        unsafe { WaitForSingleObject(self.0, time.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: 이 값만 가진 핸들을 한 번 닫는다.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn is_on() -> bool {
    Signal::exists(super::COLLECTOR)
}

fn collector() -> Result<PathBuf, String> {
    Ok(folder().ok_or(tr("사용자 폴더를 찾지 못했습니다.", "Could not find the user folder."))?.join("knoll-collector.exe"))
}

/// 내려받은 파일을 옮기거나 지워도 계속 돌도록 사본을 만들어 실행한다.
pub fn turn_on() -> Result<(), String> {
    let (own, copy) = (env::current_exe().map_err(|e| e.to_string())?, collector()?);
    stop()?;
    let _ = fs::create_dir_all(copy.parent().unwrap_or(Path::new("")));
    fs::copy(own, &copy).map_err(|e| trf!("수집기를 복사하지 못했습니다. ({e})", "Could not copy the collector. ({e})"))?;
    let command = format!("\"{}\" --collect", copy.display());
    run(system32("reg.exe"), &["add", RUN, "/v", NAME, "/t", "REG_SZ", "/d", &command, "/f"]).map_err(|_| tr("로그인할 때 실행되도록 등록하지 못했습니다.", "Could not register the collector to start at sign-in."))?;
    // 작업 관리자에서 꺼 둔 적이 있으면 그 기록이 남아 실행을 막는다.
    let _ = run(system32("reg.exe"), &["delete", APPROVED, "/v", NAME, "/f"]);
    start(&copy)
}

fn start(copy: &Path) -> Result<(), String> {
    std::process::Command::new(copy).arg("--collect").current_dir(copy.parent().unwrap_or(copy)).spawn().map_err(|e| trf!("수집기를 실행하지 못했습니다. ({e})", "Could not start the collector. ({e})"))?;
    wait_until(is_on).then_some(()).ok_or(tr("수집기가 시작되지 않았습니다.", "The collector did not start.").into())
}

pub fn turn_off() -> Result<(), String> {
    stop()?;
    // 이미 없으면 실패하므로 결과를 보지 않고 남았는지로 확인한다.
    for key in [RUN, APPROVED] {
        let _ = run(system32("reg.exe"), &["delete", key, "/v", NAME, "/f"]);
    }
    if run(system32("reg.exe"), &["query", RUN, "/v", NAME]).is_ok() {
        return Err(tr("자동 실행 등록을 지우지 못했습니다.", "Could not remove the startup entry.").into());
    }
    let copy = collector()?;
    // 신호가 사라진 뒤에도 프로세스가 끝날 때까지 잠깐 파일이 잠겨 있다.
    wait_until(|| !copy.exists() || fs::remove_file(&copy).is_ok()).then_some(()).ok_or(tr("수집기 파일을 지우지 못했습니다.", "Could not delete the collector file.").into())
}

fn stop() -> Result<(), String> {
    if let Some(signal) = Signal::open(super::COLLECTOR) {
        // SAFETY: 방금 연 핸들이다.
        let _ = unsafe { SetEvent(signal.0) };
    }
    wait_until(|| !is_on()).then_some(()).ok_or(tr("수집기가 멈추지 않았습니다.", "The collector did not stop.").into())
}

/// 새 버전의 Knoll을 열면 돌고 있는 수집기도 바꾼다.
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

// ---- 관리자 권한이 필요한 기록

/// 일반 권한으로는 바꿀 수 없는 폴더에 두어, 다른 프로그램이 스크립트를 바꿔 관리자 권한을 얻지 못하게 한다.
fn admin_folder() -> PathBuf {
    PathBuf::from(env::var_os("ProgramW6432").or(env::var_os("ProgramFiles")).unwrap_or(r"C:\Program Files".into())).join("Knoll")
}

pub fn hardware_file() -> PathBuf {
    admin_folder().join("hardware.json")
}

pub fn admin_is_on() -> bool {
    admin_folder().join("hardware.ps1").is_file()
}

/// 관리자 창에서 실행할 스크립트. 폴더는 바꿔치기할 수 있는 환경변수가 아니라 Windows에 물어 정한다.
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

/// Windows의 승인 창을 한 번 띄운다.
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
        // SAFETY: 방금 연 핸들이다.
        unsafe { SetEvent(Signal::open(&name).unwrap().0) }.unwrap();
        assert!(signal.wait(Duration::ZERO));
        drop(signal);
        assert!(!Signal::exists(&name));
    }

    /// 권한을 얻기 전에 문법 오류를 찾는다. 실행하지는 않는다.
    #[test]
    fn admin_scripts_parse() {
        for script in [admin_script(true), admin_script(false), include_str!("../windows_hardware.ps1").into()] {
            let text = STANDARD.encode(script);
            let check = format!("$e = $null; $null = [Management.Automation.Language.Parser]::ParseInput([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{text}')), [ref]$null, [ref]$e); @($e).Count");
            assert_eq!(powershell(&check).unwrap(), 0);
        }
    }
}
