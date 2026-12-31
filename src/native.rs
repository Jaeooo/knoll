//! Reads installed apps, startup entries, ports and environment variables through the Windows API. collect and system interpret them.
use crate::lang::{tr, trf};
use crate::parse::without_version;
use crate::perf::sample::each_process;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::{env, ffi::c_void, fs};
use windows::ApplicationModel::Package;
use windows::Management::Deployment::PackageManager;
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, MAX_PATH, UNICODE_STRING};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::System::Services::*;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::*;
use windows::core::{BSTR, HSTRING, Interface, PCWSTR, PWSTR, Result, w};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE, Type};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const UNINSTALL: &str = r"Microsoft\Windows\CurrentVersion\Uninstall";
const STORE_TASKS: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

/// COM stays on only while this is alive.
struct Com(bool);

impl Com {
    fn new() -> Self {
        // SAFETY: turned off in Drop on the same thread, and only if this succeeded.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs with the one turned on in new.
            unsafe { CoUninitialize() };
        }
    }
}

pub fn apps() -> Value {
    let _com = Com::new();
    let starts = start_menu();
    let titles = store_titles(&starts);
    let by_name: HashMap<String, &str> = starts.iter().map(|(name, id)| (name.to_lowercase(), id.as_str())).collect();
    let app_id = |name: &str| {
        let name = name.trim().to_lowercase();
        by_name.get(&name).or_else(|| by_name.get(without_version(&name))).copied().unwrap_or_default()
    };
    let mut desktop = vec![];
    for (root, path) in [
        (LOCAL_MACHINE, format!(r"Software\{UNINSTALL}")),
        (LOCAL_MACHINE, format!(r"Software\WOW6432Node\{UNINSTALL}")),
        (CURRENT_USER, format!(r"Software\{UNINSTALL}")),
    ] {
        for key in children(root, &path) {
            let text = |name: &str| text(&key, name);
            let name = text("DisplayName");
            if name.is_empty() || key.get_u32("SystemComponent").is_ok_and(|v| v == 1) || !text("ParentKeyName").is_empty() {
                continue;
            }
            let icon = text("DisplayIcon");
            desktop.push(json!({
                "path": app_folder(&text("InstallLocation"), &text("UninstallString"), &icon),
                "version": text("DisplayVersion"), "detail": text("Publisher"), "date": text("InstallDate"),
                "size": key.get_u32("EstimatedSize").unwrap_or(0) as u64 * 1024,
                "uninstall": uninstaller(&text("UninstallString")).filter(|_| key.get_u32("NoRemove").unwrap_or(0) != 1),
                "appId": app_id(&name), "icon": icon, "name": name,
            }));
        }
    }
    let (packages, store_error) = match packages() {
        Ok(found) => (found, String::new()),
        Err(e) => (vec![], e.message()),
    };
    let store: Vec<Value> = packages
        .iter()
        .filter_map(|p| {
            let (title, id) = titles.get(&p.family)?;
            Some(json!({ "name": title, "appId": id, "version": p.version, "detail": p.name, "path": p.path }))
        })
        .collect();
    let wsl: Vec<Value> = children(CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Lxss")
        .filter(|key| !text(key, "DistributionName").is_empty())
        .map(|key| {
            let disk = Some(text(&key, "VhdFileName")).filter(|d| !d.is_empty()).unwrap_or("ext4.vhdx".into());
            let generation = key.get_u32("Version").map_or("WSL".into(), |v| format!("WSL {v}"));
            json!({ "name": text(&key, "DistributionName"), "generation": generation, "path": text(&key, "BasePath"), "disk": disk })
        })
        .collect();
    let wsl_version = packages.iter().find(|p| p.name == "MicrosoftCorporationII.WindowsSubsystemForLinux").map(|p| p.version.clone());
    json!({ "desktop": desktop, "store": store, "storeError": store_error, "wsl": wsl, "wslVersion": wsl_version.unwrap_or_default() })
}

pub fn system() -> Value {
    let _com = Com::new();
    let (variables, folders) = environment();
    json!({
        "startup": startup(), "storeStartup": store_startup(), "tasks": tasks().unwrap_or_default(), "services": services().unwrap_or_default(),
        "ports": ports(), "variables": variables, "folders": folders,
    })
}

/// Programs registered to start automatically
pub fn startup() -> Vec<Value> {
    let entry = |name: &str, exe: String, mine: bool, list: &str| {
        let root = if mine { CURRENT_USER } else { LOCAL_MACHINE };
        let state = root.open(format!(r"{APPROVED}\{list}")).and_then(|k| k.get_value(name)).ok().and_then(|v| v.first().copied());
        json!({ "name": name, "detail": label(&exe), "path": exe, "list": list, "mine": mine, "state": state.unwrap_or(2) })
    };
    let mut found = vec![];
    for (mine, path, list) in [(true, RUN, "Run"), (false, RUN, "Run"), (false, &RUN.replace("Software", r"Software\WOW6432Node"), "Run32")] {
        let Ok(key) = if mine { CURRENT_USER } else { LOCAL_MACHINE }.open(path) else { continue };
        for (name, _) in key.values().into_iter().flatten().filter(|(name, _)| !name.is_empty()) {
            found.push(entry(&name, exe_in(&text(&key, &name)), mine, list));
        }
    }
    for (mine, id) in [(true, &FOLDERID_Startup), (false, &FOLDERID_CommonStartup)] {
        for file in known_folder(id).and_then(|f| fs::read_dir(f).ok()).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("desktop.ini") || !file.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let path = file.path();
            let shortcut = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            let target = if shortcut { shortcut_target(&path).unwrap_or_default() } else { path.display().to_string() };
            found.push(entry(&name, target, mine, "StartupFolder"));
        }
    }
    found
}

/// Startup tasks of Store apps. State 2 and 4 mean on.
fn store_startup() -> Vec<Value> {
    let (packages, titles) = (packages().unwrap_or_default(), store_titles(&start_menu()));
    let mut found = vec![];
    for package in &packages {
        for key in children(CURRENT_USER, &format!(r"{STORE_TASKS}\{}", package.family)) {
            if let (Ok(state), Ok(_)) = (key.get_u32("State"), key.get_value("UserEnabledStartupOnce")) {
                let name = titles.get(&package.family).map_or(&package.name, |(title, _)| title);
                found.push(json!({ "name": name, "path": package.path, "on": state == 2 || state == 4 }));
            }
        }
    }
    found
}

fn tasks() -> Result<Vec<Value>> {
    let me = myself();
    let mut found = vec![];
    // SAFETY: COM is on, and the windows crate releases the objects we get.
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none)?;
        let mut folders = vec![service.GetFolder(&BSTR::from(r"\"))?];
        while let Some(folder) = folders.pop() {
            if let Ok(inner) = folder.GetFolders(0) {
                for i in 1..=inner.Count()? {
                    let inner = inner.get_Item(&VARIANT::from(i))?;
                    if ![r"\Microsoft", r"\SoftLanding"].contains(&inner.Path()?.to_string().as_str()) {
                        folders.push(inner);
                    }
                }
            }
            let Ok(list) = folder.GetTasks(TASK_ENUM_HIDDEN.0) else { continue };
            // Do not lose the rest because of one task we may not read.
            found.extend((1..=list.Count()?).filter_map(|i| task(&list.get_Item(&VARIANT::from(i)).ok()?, &me).ok()));
        }
    }
    Ok(found)
}

/// SAFETY: call this on a thread where COM is on.
unsafe fn task(task: &IRegisteredTask, me: &[String]) -> Result<Value> {
    // SAFETY: every out pointer is a live variable.
    unsafe {
        let definition = task.Definition()?;
        let (actions, triggers, principal) = (definition.Actions()?, definition.Triggers()?, definition.Principal()?);
        let mut command = BSTR::new();
        if let Ok(action) = actions.get_Item(1).and_then(|a| a.cast::<IExecAction>()) {
            action.Path(&mut command)?;
        }
        let command = command.to_string();
        let exe = Some(exe_in(&command)).filter(|e| !e.is_empty()).unwrap_or(command);
        let (mut owner, mut level) = (BSTR::new(), TASK_RUNLEVEL_LUA);
        principal.UserId(&mut owner)?;
        principal.RunLevel(&mut level)?;
        let owner = owner.to_string();
        let mut kinds = vec![];
        let mut count = 0;
        triggers.Count(&mut count)?;
        for i in 1..=count {
            let mut kind = TASK_TRIGGER_TYPE2::default();
            triggers.get_Item(i)?.Type(&mut kind)?;
            kinds.push(match kind {
                TASK_TRIGGER_LOGON => "logon",
                TASK_TRIGGER_BOOT => "boot",
                TASK_TRIGGER_SESSION_STATE_CHANGE => "session",
                TASK_TRIGGER_DAILY => "daily",
                TASK_TRIGGER_WEEKLY => "weekly",
                TASK_TRIGGER_TIME => "time",
                _ => "other",
            });
        }
        Ok(json!({
            "name": task.Name()?.to_string(), "id": task.Path()?.to_string(), "detail": label(&exe), "path": exe,
            "on": task.Enabled()?.as_bool(), "triggers": kinds,
            "mine": level == TASK_RUNLEVEL_LUA && me.iter().any(|m| m.eq_ignore_ascii_case(&owner)),
        }))
    }
}

/// The three ways a scheduled task names its owner: PC\name, name, SID
fn myself() -> Vec<String> {
    let mut found = vec![];
    // SAFETY: buffer sizes are passed along, and the opened token and returned text are each released once.
    unsafe {
        let (mut name, mut length) = ([0u16; 512], 512);
        if GetUserNameExW(NameSamCompatible, Some(PWSTR(name.as_mut_ptr())), &mut length) {
            let name = wide(&name);
            found.extend(name.rsplit_once('\\').map(|(_, short)| short.to_string()));
            found.push(name);
        }
        let (mut token, mut user, mut size, mut sid) = (HANDLE::default(), [0u64; 32], 0, PWSTR::null());
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_ok() {
            let read = GetTokenInformation(token, TokenUser, Some(user.as_mut_ptr().cast()), size_of_val(&user) as u32, &mut size);
            if read.is_ok() && ConvertSidToStringSidW((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut sid).is_ok() {
                found.extend(sid.to_string());
                LocalFree(Some(HLOCAL(sid.0.cast())));
            }
            let _ = CloseHandle(token);
        }
    }
    found.retain(|f| !f.is_empty());
    found
}

/// Services that start by themselves and do not ship with Windows
fn services() -> Result<Vec<Value>> {
    let windows = windows_folder();
    let mut found = vec![];
    // SAFETY: allocates an 8-byte aligned buffer of the size the first call reported, and reads only as many entries as Windows filled in.
    unsafe {
        let manager = OpenSCManagerW(None, None, SC_MANAGER_ENUMERATE_SERVICE)?;
        let (mut size, mut count) = (0, 0);
        let mut buffer: Vec<u64> = vec![];
        let mut read = |buffer: &mut [u64]| {
            let bytes = std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), buffer.len() * 8);
            EnumServicesStatusExW(manager, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, Some(bytes), &mut size, &mut count, None, None)
                .map_err(|_| size)
        };
        let mut complete = false;
        // Services may be added in the meantime, so leave some room and retry only a few times.
        for _ in 0..4 {
            match read(&mut buffer) {
                Ok(()) => {
                    complete = true;
                    break;
                }
                Err(more) => buffer = vec![0; buffer.len() + more as usize / 8 + 512],
            }
        }
        let count = if complete { count } else { 0 };
        for service in std::slice::from_raw_parts(buffer.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) {
            let name = service.lpServiceName.to_string().unwrap_or_default();
            let Ok(key) = LOCAL_MACHINE.open(format!(r"SYSTEM\CurrentControlSet\Services\{name}")) else { continue };
            let command = text(&key, "ImagePath");
            if key.get_u32("Start").is_ok_and(|s| s == 2) && !command.is_empty() && !command.to_lowercase().contains(&windows) {
                let running = service.ServiceStatusProcess.dwCurrentState == SERVICE_RUNNING;
                found.push(json!({ "name": service.lpDisplayName.to_string().unwrap_or_default(), "path": exe_in(&command), "running": running }));
            }
        }
        let _ = CloseServiceHandle(manager);
    }
    Ok(found)
}

/// Converts 100ns units since 1601 to ms since 1970. 0 if empty.
pub fn filetime(value: u64) -> u64 {
    (value / 10_000).saturating_sub(11_644_473_600_000)
}

/// Paths of the programs running now (lowercase)
pub fn running_programs() -> Vec<String> {
    let mut found = BTreeSet::new();
    each_process(|id, _, _| {
        found.insert(process(id as u32).0.to_lowercase());
    });
    found.into_iter().filter(|p| !p.is_empty()).collect()
}

fn ports() -> Vec<Value> {
    // For each process ID, its ports and whether they are open to the outside
    let mut owners: HashMap<u32, (BTreeSet<u16>, bool)> = HashMap::new();
    let mut add = |pid: u32, port: u32, open: bool| {
        let owner = owners.entry(pid).or_default();
        owner.0.insert(u16::from_be(port as u16));
        owner.1 |= open;
    };
    // SAFETY: the table starts with a count, followed by that many rows. The buffer has the size Windows asked for.
    unsafe {
        let table = listeners(AF_INET.0 as u32);
        if let Some(table) = table.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>().as_ref().filter(|_| !table.is_empty()) {
            for row in std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize) {
                add(row.dwOwningPid, row.dwLocalPort, row.dwLocalAddr.to_ne_bytes()[0] != 127);
            }
        }
        let table = listeners(AF_INET6.0 as u32);
        if let Some(table) = table.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>().as_ref().filter(|_| !table.is_empty()) {
            for row in std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize) {
                add(row.dwOwningPid, row.dwLocalPort, std::net::Ipv6Addr::from(row.ucLocalAddr) != std::net::Ipv6Addr::LOCALHOST);
            }
        }
    }
    let windows = windows_folder();
    let mut found = vec![];
    each_process(|id, name, created| {
        let Some((ports, open)) = owners.get(&(id as u32)) else { return };
        let (path, command) = process(id as u32);
        // Leave out ports opened by Windows itself. System processes whose path cannot be read are filtered by name.
        let own = ["System", "svchost.exe", "lsass.exe", "wininit.exe", "services.exe", "spoolsv.exe"];
        if path.to_lowercase().starts_with(&windows) || own.contains(&name) {
            return;
        }
        found.push(json!({
            "name": name.strip_suffix(".exe").unwrap_or(name), "detail": label(&path), "path": path, "script": script_in(&command),
            // Converts 100ns units since 1601 to ms since 1970.
            "started": (created > 0).then(|| created / 10_000 - 11_644_473_600_000), "ports": ports, "open": open,
        }));
    });
    found
}

fn listeners(family: u32) -> Vec<u32> {
    let (mut size, mut buffer) = (0, vec![]);
    for _ in 0..4 {
        // SAFETY: the buffer size is passed along. If it is too small, the needed size is returned.
        let status = unsafe {
            GetExtendedTcpTable(Some(buffer.as_mut_ptr() as *mut c_void), &mut size, false, family, TCP_TABLE_OWNER_PID_LISTENER, 0)
        };
        if status == 0 && !buffer.is_empty() {
            return buffer;
        }
        size += 1024;
        buffer = vec![0u32; size as usize / 4 + 1];
    }
    vec![]
}

/// The path and command line of an executable. Empty for other users' processes, which we may not read.
fn process(id: u32) -> (String, String) {
    // SAFETY: buffer sizes are passed along, and the opened handle is closed once. The command text points into the same buffer.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { return Default::default() };
        let (mut path, mut length) = ([0u16; 1024], 1024);
        let read = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let mut command = vec![0u64; 9000];
        let mut size = 0;
        let status = NtQueryInformationProcess(handle, ProcessCommandLineInformation, command.as_mut_ptr().cast(), 72_000, &mut size);
        let _ = CloseHandle(handle);
        let command = if status.is_ok() {
            let found = &*command.as_ptr().cast::<UNICODE_STRING>();
            if found.Buffer.is_null() { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(found.Buffer.0, found.Length as usize / 2)) }
        } else {
            String::new()
        };
        (if read.is_ok() { wide(&path) } else { String::new() }, command)
    }
}

/// Variable values may hold API keys, so only names are read, except for PATH.
fn environment() -> (Vec<Value>, Vec<Value>) {
    let (mut variables, mut folders) = (vec![], vec![]);
    for (scope, root, path) in
        [("user", CURRENT_USER, "Environment"), ("system", LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment")]
    {
        let Ok(key) = root.open(path) else { continue };
        let names = key.values().into_iter().flatten().map(|(name, _)| name);
        variables.extend(names.filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("Path")).map(|name| json!({ "name": name, "scope": scope })));
        let path = text(&key, "Path");
        folders.extend(path.split(';').map(|f| f.trim().trim_matches('"')).filter(|f| !f.is_empty()).map(|f| json!({ "path": f, "scope": scope })));
    }
    (variables, folders)
}

/// (name, AppID) of the apps in the Start menu
fn start_menu() -> Vec<(String, String)> {
    let mut found = vec![];
    // SAFETY: COM is on, and each returned text is released once.
    unsafe {
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else { return found };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return found };
        let mut item = [None];
        while items.Next(&mut item, None).is_ok() {
            let Some(item) = item[0].take() else { break };
            let text = |kind| {
                item.GetDisplayName(kind).map(|text| {
                    let copy = text.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(text.0.cast()));
                    copy
                })
            };
            if let (Ok(name), Ok(id)) = (text(SIGDN_NORMALDISPLAY), text(SIGDN_PARENTRELATIVEPARSING)) {
                found.push((name, id));
            }
        }
    }
    found
}

/// The AppID of a Store app is "package!app". For each package, the name shown on screen and the AppID
fn store_titles(starts: &[(String, String)]) -> HashMap<String, (String, String)> {
    let mut starts: Vec<_> = starts.iter().collect();
    // In a package with several apps, keep the chosen name from changing on every read.
    starts.sort();
    starts.into_iter().filter_map(|(name, id)| Some((id.split_once('!')?.0.to_string(), (name.clone(), id.clone())))).collect()
}

struct StoreApp {
    name: String,
    family: String,
    version: String,
    path: String,
}

fn packages() -> Result<Vec<StoreApp>> {
    let read = |package: Package| -> Result<StoreApp> {
        let id = package.Id()?;
        let v = id.Version()?;
        // Older Windows 10 has no InstalledPath, so go through the folder.
        let path = package.InstalledPath().or_else(|_| package.InstalledLocation()?.Path());
        Ok(StoreApp {
            name: id.Name()?.to_string(),
            family: id.FamilyName()?.to_string(),
            version: format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision),
            path: path.unwrap_or_default().to_string(),
        })
    };
    // An empty SID means the current user and needs no administrator rights.
    Ok(PackageManager::new()?.FindPackagesByUserSecurityId(&HSTRING::new())?.into_iter().filter_map(|p| read(p).ok()).collect())
}

fn children(root: &'static Key, path: &str) -> impl Iterator<Item = Key> {
    let key = root.open(path).ok();
    let names: Vec<String> = key.as_ref().and_then(|k| k.keys().ok()).into_iter().flatten().collect();
    names.into_iter().filter_map(move |name| key.as_ref()?.open(name).ok())
}

/// A text value. Expands variables such as %SystemRoot%. Empty if missing.
fn text(key: &Key, name: &str) -> String {
    match key.get_type(name) {
        Ok(Type::ExpandString) => expand(&key.get_string(name).unwrap_or_default()),
        Ok(Type::String) => key.get_string(name).unwrap_or_default(),
        Ok(Type::U32) => key.get_u32(name).map(|v| v.to_string()).unwrap_or_default(),
        _ => String::new(),
    }
}

fn expand(value: &str) -> String {
    let mut parts = value.split('%');
    let mut found = parts.next().unwrap_or_default().to_string();
    let mut parts = parts.peekable();
    while let Some(name) = parts.next() {
        match env::var(name).ok().filter(|_| !name.is_empty() && parts.peek().is_some()) {
            Some(known) => {
                found += &known;
                found += parts.next().unwrap_or_default();
            }
            None => found = found + "%" + name,
        }
    }
    found
}

/// Commands may carry arguments such as tokens, so keep only the executable path.
fn exe_in(command: &str) -> String {
    let command = expand(command);
    let command = command.trim();
    if let Some((path, _)) = command.strip_prefix('"').and_then(|c| c.split_once('"')).filter(|(p, _)| !p.is_empty()) {
        return path.into();
    }
    let lower = command.to_ascii_lowercase();
    let end = lower.match_indices(".exe").map(|(at, _)| at + 4).find(|end| *end > 4 && command[*end..].chars().next().is_none_or(char::is_whitespace));
    end.map_or(String::new(), |end| command[..end].into())
}

/// Splits the uninstall command an app registered into (program, arguments). None if the program is not on a drive of this PC.
fn uninstaller(command: &str) -> Option<(String, String)> {
    let command = expand(command);
    let command = command.trim();
    let program = exe_in(command);
    // A bare msiexec means the one in System32, and an entry registered as repair (/I) is opened as uninstall too.
    if Path::new(&program).file_name().is_some_and(|n| n.eq_ignore_ascii_case("msiexec.exe")) {
        let id = command.get(command.find('{')?..)?.get(..38)?;
        let valid = id.ends_with('}') && id[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        return valid.then(|| (crate::collect::system32("msiexec.exe").display().to_string(), format!("/X{id}")));
    }
    let args = command.trim_start_matches('"').strip_prefix(&program)?.trim_start_matches('"').trim();
    (program.get(1..3) == Some(r":\") && Path::new(&program).is_file()).then(|| (program.clone(), args.into()))
}

/// Opens it like a double-click in Explorer. If the program needs administrator rights, Windows shows its approval window.
pub fn open(path: &str, args: &str) -> std::result::Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let _com = Com::new();
    let (file, args, folder) = (HSTRING::from(path), HSTRING::from(args), Path::new(path).parent().map(|p| HSTRING::from(p.as_os_str())).unwrap_or_default());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        lpDirectory: PCWSTR(folder.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the struct and the three strings live until the call ends.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
        if e.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult() {
            tr("승인하지 않아 열지 않았습니다.", "It was not opened because you did not approve it.").into()
        } else {
            trf!("열지 못했습니다. ({})", "Could not open it. ({})", e.message())
        }
    })
}

/// Keeps only the script path, so that a development server can be recognized. Other arguments may hold secrets.
fn script_in(command: &str) -> String {
    let (mut quoted, mut words, mut word) = (false, vec![], String::new());
    for c in command.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => words.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    words.push(word);
    let script = |word: &String| {
        let bytes = word.as_bytes();
        let full = bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/');
        let known = ["js", "ts", "jsx", "tsx", "cjs", "mjs", "cts", "mts", "py"];
        full && Path::new(word).extension().is_some_and(|e| known.iter().any(|k| e.eq_ignore_ascii_case(k)))
    };
    words.into_iter().find(script).unwrap_or_default()
}

/// For an app that does not give its install location, use the folder of its uninstaller. The icon is trusted only if it is inside that folder too.
fn app_folder(location: &str, uninstall: &str, icon: &str) -> String {
    if !location.trim_matches(['"', ' ']).is_empty() {
        return location.into();
    }
    let command = uninstall.strip_prefix('"').unwrap_or(uninstall).split('"').next().unwrap_or_default();
    let Some(end) = command.to_ascii_lowercase().rfind(".exe") else { return String::new() };
    let Some((folder, _)) = command[..end].rsplit_once('\\') else { return String::new() };
    let (lower, icon) = (folder.to_lowercase(), icon.trim_matches('"').to_lowercase());
    let full = lower.as_bytes().get(1..3) == Some(br":\");
    if full && !lower.starts_with(&windows_folder()) && icon.starts_with(&format!(r"{lower}\")) { folder.into() } else { String::new() }
}

/// The name a program gives itself
fn label(exe: &str) -> String {
    // Opening a network path would connect to another computer, so skip it.
    if !Path::new(exe).is_absolute() || exe.starts_with(r"\\") {
        return String::new();
    }
    let file = HSTRING::from(exe);
    // SAFETY: the buffer has the size Windows reported, and the returned pointer points into that buffer.
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        let mut data = vec![0u8; size as usize];
        if size == 0 || GetFileVersionInfoW(&file, None, size, data.as_mut_ptr().cast()).is_err() {
            return String::new();
        }
        let find = |path: PCWSTR| {
            let (mut value, mut length) = (std::ptr::null_mut(), 0);
            (VerQueryValueW(data.as_ptr().cast(), path, &mut value, &mut length).as_bool() && length > 0).then_some((value, length as usize))
        };
        let own = find(w!(r"\VarFileInfo\Translation")).filter(|(_, bytes)| *bytes >= 4).map(|(v, _)| {
            let v = v.cast::<u16>();
            format!("{:04x}{:04x}", v.read_unaligned(), v.add(1).read_unaligned())
        });
        for language in own.into_iter().chain(["040904b0", "040904e4", "04090000"].map(String::from)) {
            if let Some((value, length)) = find(PCWSTR(HSTRING::from(format!(r"\StringFileInfo\{language}\FileDescription")).as_ptr())) {
                return wide(std::slice::from_raw_parts(value.cast::<u16>(), length)).trim().into();
            }
        }
    }
    String::new()
}

fn shortcut_target(file: &Path) -> Result<String> {
    let mut path = [0u16; MAX_PATH as usize];
    // SAFETY: COM is on, and the slice carries the buffer size.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(file), STGM_READ)?;
        link.GetPath(&mut path, std::ptr::null_mut(), 0)?;
    }
    Ok(wide(&path))
}

pub fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    // SAFETY: the returned text is released once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let copy = path.to_string().ok();
        CoTaskMemFree(Some(path.0.cast()));
        copy.map(PathBuf::from)
    }
}

/// "c:\windows\" in lowercase
fn windows_folder() -> String {
    crate::collect::system32("").parent().map_or(r"c:\windows\".into(), |p| format!(r"{}\", p.display().to_string().trim_end_matches('\\').to_lowercase()))
}

fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(text.split(|c| *c == 0).next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_commands_are_split_and_checked() {
        let here = env::current_exe().unwrap().display().to_string();
        assert_eq!(uninstaller(&format!(r#""{here}" /uninstall  /a "b c""#)), Some((here.clone(), r#"/uninstall  /a "b c""#.into())));
        assert_eq!(uninstaller(&format!("{here} -us")), Some((here.clone(), "-us".into())));
        assert_eq!(uninstaller(&here), Some((here.clone(), String::new())));
        let id = "{01234567-89AB-cdef-0123-456789ABCDEF}";
        let (program, args) = uninstaller(&format!("MsiExec.exe /I{id}")).unwrap();
        assert!(Path::new(&program).is_file() && args == format!("/X{id}"));
        for broken in ["", "MsiExec.exe /I{x}", "MsiExec.exe /I", "powershell.exe -File x.ps1", r"C:\없는 폴더\x.exe /S", r"\\knoll.invalid\a\x.exe", &format!("{here}.gone.exe")] {
            assert_eq!(uninstaller(broken), None, "{broken}");
        }
    }

    #[test]
    fn commands_lose_their_arguments() {
        assert_eq!(exe_in(r#""C:\a b\x.exe" --token=secret"#), r"C:\a b\x.exe");
        assert_eq!(exe_in(r"C:\a b\X.EXE --token=secret"), r"C:\a b\X.EXE");
        assert_eq!(exe_in(r"C:\my.exe.d\x.exe /s"), r"C:\my.exe.d\x.exe");
        assert_eq!(exe_in("rundll32 secret"), "");
        assert!(exe_in(r"%SystemRoot%\x.exe -k").to_lowercase().ends_with(r"windows\x.exe"));
        assert_eq!(expand("100% %없는변수% a%"), "100% %없는변수% a%");
    }

    #[test]
    fn only_script_paths_are_kept() {
        assert_eq!(script_in(r#"node "C:\my app\server.mjs" --key C:\secret.txt"#), r"C:\my app\server.mjs");
        assert_eq!(script_in(r"python C:/x/run.py token"), "C:/x/run.py");
        assert_eq!(script_in(r"node --config=C:\x\a.js server.js"), "");
    }

    #[test]
    fn folder_comes_from_the_uninstaller_only_when_the_icon_agrees() {
        assert_eq!(app_folder("", r#""C:\Apps\X\unins000.exe" /S"#, r"C:\Apps\X\x.exe,0"), r"C:\Apps\X");
        assert_eq!(app_folder("", r#""C:\Apps\X\unins000.exe""#, r"C:\Other\x.ico"), "");
        assert_eq!(app_folder("", r"C:\Windows\System32\x.exe", r"C:\Windows\System32\x.exe"), "");
        assert_eq!(app_folder("", "MsiExec.exe /X{0}", ""), "");
    }

    #[test]
    fn finds_a_listening_port_of_this_process() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let found = ports();
        let mine = found.iter().find(|p| p["ports"].as_array().unwrap().contains(&json!(port))).unwrap();
        assert!(mine["open"] == false && !mine["path"].as_str().unwrap().is_empty() && mine["started"].as_i64().unwrap() > 1_700_000_000_000);
    }
}
