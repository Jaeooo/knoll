use crate::lang::{tr, trf};
use crate::actions::{Action, Kind};
use crate::history::{Done, what};
use crate::parse::{frontmatter, name_version, plugin_details, remote_label, version_in};
#[cfg(windows)]
use crate::parse::install_date;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};
use std::{env, fs, sync::mpsc, thread};

#[derive(Serialize, Default)]
pub struct Item {
    pub name: String,
    pub version: String,
    pub detail: String,
    pub path: String,
    pub source: String,
    /// "YYYY-MM-DD", an ISO time or epoch milliseconds. The page turns it into a local date.
    pub date: Value,
    pub off: bool,
    /// A startup entry that is still registered although its executable is gone
    pub missing: bool,
    /// When the app was last opened (epoch milliseconds). None means there is no record, not that the app is unused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened: Option<u64>,
    /// A program in the app's folder is running now.
    pub running: bool,
    /// PNG data URL. Only apps have one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Bytes. Folders take a long time, so they are sent separately as Extras after the list is shown.
    pub size: Option<u64>,
    /// Only on skills that Claude Code can use.
    pub usage: Option<Usage>,
    pub actions: Vec<Action>,
    /// Tokens on the usage screen
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<crate::usage::Tokens>,
    /// (epoch seconds of each half hour, dollars). The page groups them by local date.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<(u64, f64)>,
    /// Why it cannot be cleaned up here
    pub note: &'static str,
}

#[derive(Serialize)]
pub struct Usage {
    pub count: u64,
    last: u64,
}

#[derive(Serialize)]
pub struct Section {
    pub id: &'static str,
    pub label: &'static str,
    pub items: Vec<Item>,
}

#[derive(Serialize)]
pub struct Inventory {
    pub host: String,
    pub sections: Vec<Section>,
    pub warnings: Vec<String>,
    /// AI tools that can be asked what to clean up
    pub advisers: Vec<&'static str>,
    /// Categories that were not fully read. Items missing from them must not be treated as deleted.
    #[serde(skip)]
    pub partial: Vec<&'static str>,
}

impl Inventory {
    /// The number of an action, and the record to keep once it is done
    pub fn actions(&self) -> HashMap<u64, (Action, Done)> {
        let items = self.sections.iter().flat_map(|s| s.items.iter().map(|i| (s.id, i)));
        let each = items.flat_map(|(section, i)| i.actions.iter().map(move |a| (section, i, a)));
        each.map(|(section, i, a)| {
            let done = Done { at: 0, section: section.into(), name: i.name.clone(), path: i.path.clone(), size: i.size, what: what(a).into(), restored: false, left: vec![] };
            (a.id, (a.clone(), done))
        })
        .collect()
    }
}

#[derive(Default)]
struct Found {
    items: Vec<Item>,
    warnings: Vec<String>,
    /// Development environments that turn up while reading the app list, such as WSL
    dev: Vec<Item>,
}

pub fn collect(extra_roots: &[PathBuf]) -> Inventory {
    let home = env::home_dir().unwrap_or_default();
    let mut warnings: Vec<String> = extra_roots
        .iter()
        .filter(|r| !r.is_dir())
        .map(|r| trf!("폴더를 찾을 수 없음: {}", "Folder not found: {}", r.display()))
        .collect();
    #[cfg(windows)]
    let system = thread::spawn(crate::system::system);
    let (apps, packages, runtimes, (projects, folders)) = thread::scope(|s| {
        let apps = s.spawn(|| apps().unwrap_or_else(|e| Found { warnings: vec![trf!("앱: {e}", "Apps: {e}")], ..Default::default() }));
        let packages = s.spawn(|| packages(&home));
        let runtimes = s.spawn(|| runtimes(&home));
        let projects = projects(std::iter::once(&home).chain(extra_roots));
        (joined(apps.join(), tr("앱", "Apps"), &mut warnings), joined(packages.join(), tr("CLI 패키지", "CLI packages"), &mut warnings), joined(runtimes.join(), tr("런타임", "Runtime"), &mut warnings), projects)
    });
    let mut partial = vec![];
    partial.extend((!apps.warnings.is_empty()).then_some("apps"));
    partial.extend((!packages.warnings.is_empty()).then_some("packages"));
    warnings.extend(apps.warnings);
    warnings.extend(packages.warnings);
    #[cfg(windows)]
    let system = system.join().unwrap_or_else(|_| Err(tr("읽는 중에 오류가 났습니다. 자세한 내용은 knoll.log에 있습니다.", "Something went wrong while reading. See knoll.log for details.").into())).unwrap_or_else(|e| {
        warnings.push(trf!("자동 실행, 포트, 환경변수: {e}", "Startup, ports, environment variables: {e}"));
        Default::default()
    });
    let dev = apps.dev.into_iter().chain(runtimes).chain(vscode_extensions(&home)).chain(folders).chain(caches(&home)).collect();
    let plugins = plugins(&home);
    let skills = skills(&home, &plugins, &projects);
    let mcp = mcp(&home, &plugins, &projects);
    let section = |id, label, items| Section { id, label, items };
    let mut inventory = Inventory {
        host: host(),
        sections: vec![
            section("apps", tr("앱", "Apps"), apps.items),
            section("packages", tr("CLI 패키지", "CLI packages"), packages.items),
            section("dev", tr("개발 환경", "Dev environment"), dev),
            section("skills", tr("스킬", "Skills"), skills),
            section("plugins", tr("플러그인", "Plugins"), plugins),
            section("mcp", tr("MCP 서버", "MCP servers"), mcp),
            section("projects", tr("프로젝트", "Projects"), projects),
            #[cfg(windows)]
            section("startup", tr("자동 실행", "Startup"), system.startup),
            #[cfg(windows)]
            section("ports", tr("열린 포트", "Open ports"), system.ports),
            #[cfg(windows)]
            section("env", tr("환경변수", "Environment variables"), system.env),
            // The history is read when its screen is opened.
            #[cfg(windows)]
            section("perf", tr("성능", "Performance"), vec![]),
        ],
        warnings,
        advisers: crate::advice::tools(),
        partial,
    };
    // A category that failed completely is empty.
    inventory.partial.extend(inventory.sections.iter().filter(|s| s.items.is_empty()).map(|s| s.id));
    // The records are large, so they are read when the usage screen is opened.
    if crate::usage::available(&home) {
        inventory.sections.push(section("usage", tr("사용량", "Usage"), vec![]));
    }
    inventory
}

fn host() -> String {
    let name = if cfg!(target_os = "macos") { run("/usr/sbin/scutil", &["--get", "ComputerName"]) } else { env::var("COMPUTERNAME").or_else(|_| run("hostname", &[])) };
    name.map(|n| n.trim().into()).unwrap_or_default()
}

// ---- Files and commands

fn text(path: impl AsRef<Path>) -> String {
    fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

fn json(path: impl AsRef<Path>) -> Value {
    serde_json::from_str(text(path).trim_start_matches('\u{feff}')).unwrap_or_default()
}

pub fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}

fn keys(value: &Value) -> Vec<String> {
    value.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
    names.sort();
    names
}

fn modified(path: impl AsRef<Path>) -> u64 {
    let time = fs::metadata(path).and_then(|m| m.modified()).ok();
    time.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

fn base_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into()
}

pub fn run(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Result<String, String> {
    run_within(READ, program, args)
}

const READ: Duration = Duration::from_secs(90);
/// Commands that change the PC, such as uninstalling, leave things half removed if cut off, so wait generously.
pub const CHANGE: Duration = Duration::from_secs(1800);

fn prepared(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    // Script-based tools such as npm look for node in PATH.
    #[cfg(not(windows))]
    if let Some(path) = SHELL_PATH.get() {
        command.env("PATH", path);
    }
    command
}

pub fn run_within(limit: Duration, program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Result<String, String> {
    finish(prepared(program, args), limit, None).and_then(|output| {
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into());
        }
        let error = String::from_utf8_lossy(&output.stderr);
        let error = if error.trim().is_empty() { String::from_utf8_lossy(&output.stdout) } else { error };
        Err(error.lines().find(|l| !l.trim().is_empty()).unwrap_or(tr("명령 실패", "The command failed")).into())
    })
}

/// Feeds text to standard input and returns (standard output, standard error). The output may hold the reason for a failure, so it is returned as is.
pub fn ask_within(limit: Duration, program: impl AsRef<std::ffi::OsStr>, args: &[&str], folder: &Path, input: String) -> Result<(String, String), String> {
    let mut command = prepared(program, args);
    command.stdin(Stdio::piped()).current_dir(folder);
    let output = finish(command, limit, Some(input))?;
    Ok((String::from_utf8_lossy(&output.stdout).into(), String::from_utf8_lossy(&output.stderr).into()))
}

/// Waits until it ends. On timeout, also ends the processes the command started.
fn finish(mut command: Command, limit: Duration, input: Option<String>) -> Result<Output, String> {
    // Group them so that the processes it starts can be ended together.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let group = format!("-{}", child.id());
    #[cfg(windows)]
    let job = crate::job::Job::holding(&child);
    // Write on a separate thread, so that we do not deadlock with a program that starts answering before it has read everything.
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        thread::spawn(move || std::io::Write::write_all(&mut stdin, input.as_bytes()));
    }
    let (send, receive) = mpsc::channel();
    thread::spawn(move || send.send(child.wait_with_output()));
    receive.recv_timeout(limit).map_err(|_| {
        #[cfg(windows)]
        job.iter().for_each(crate::job::Job::kill);
        #[cfg(unix)]
        let _ = Command::new("/bin/kill").args(["-KILL", "--", &group]).stderr(Stdio::null()).status();
        tr("응답 시간 초과", "Timed out")
    })?.map_err(|e| e.to_string())
}

/// If reading one category panics, turn it into an empty value and a warning so the rest still shows.
fn joined<T: Default>(result: thread::Result<T>, what: &str, warnings: &mut Vec<String>) -> T {
    result.unwrap_or_else(|_| {
        warnings.push(trf!("{what}: 읽는 중에 오류가 났습니다. 자세한 내용은 knoll.log에 있습니다.", "{what}: something went wrong while reading. See knoll.log for details."));
        T::default()
    })
}

/// None for a tool that is not installed.
pub fn tool(name: &str, args: &[&str]) -> Option<Result<String, String>> {
    tool_within(READ, name, args)
}

pub fn tool_within(limit: Duration, name: &str, args: &[&str]) -> Option<Result<String, String>> {
    Some(run_within(limit, find_tool(name)?, args))
}

pub fn find_tool(name: &str) -> Option<PathBuf> {
    let names = if cfg!(windows) { ["exe", "cmd", "bat"].map(|x| format!("{name}.{x}")).to_vec() } else { vec![name.to_string()] };
    let file = env::split_paths(&search_path()?)
        // An empty or relative entry means the current folder, which could run the wrong file.
        .filter(|d| d.is_absolute())
        .flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>())
        .find(|f| f.is_file())?;
    // On a Mac without the developer tools, running this file opens a window asking to install them.
    if file == Path::new("/usr/bin/python3") && run("/usr/bin/xcode-select", &["-p"]).is_err() {
        return None;
    }
    Some(file)
}

#[cfg(windows)]
fn search_path() -> Option<std::ffi::OsString> {
    env::var_os("PATH")
}

#[cfg(not(windows))]
static SHELL_PATH: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();

/// An app opened from Finder does not inherit the terminal's PATH, so ask the login shell once.
#[cfg(not(windows))]
fn search_path() -> Option<std::ffi::OsString> {
    let ask = || {
        let own = env::var("PATH").unwrap_or_default();
        // If opened from a terminal, the value is already right. Starting another shell then could fight over the terminal and hang.
        if env::var_os("TERM").is_some() {
            return own.into();
        }
        let shell = env::var("SHELL").unwrap_or("/bin/zsh".into());
        // Shell startup files may print text, so use only what follows the marker.
        let answer = run_within(Duration::from_secs(10), shell, &["-ilc", "echo knoll-path; /usr/bin/printenv PATH"]);
        let path = answer.ok().and_then(|a| path_after_mark(&a).map(String::from));
        path.unwrap_or_else(|| format!("/opt/homebrew/bin:/usr/local/bin:{own}")).into()
    };
    Some(SHELL_PATH.get_or_init(ask).clone())
}

#[cfg(any(test, not(windows)))]
fn path_after_mark(answer: &str) -> Option<&str> {
    answer.split("knoll-path\n").last()?.lines().next().filter(|p| p.starts_with('/'))
}

/// Full path of a program that ships with Windows. With a bare name, a file of the same name next to Knoll would run first.
#[cfg(windows)]
pub fn system32(name: &str) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    let mut buffer = [0; 260];
    // SAFETY: the buffer is alive and the slice carries its length.
    let length = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length.min(260)])).join(name)
}

// ---- Apps

#[cfg(windows)]
pub fn powershell(script: &str) -> Result<Value, String> {
    powershell_within(READ, script)
}

#[cfg(windows)]
pub fn powershell_within(limit: Duration, script: &str) -> Result<Value, String> {
    let output = run_within(limit, system32(r"WindowsPowerShell\v1.0\powershell.exe"), &["-NoProfile", "-NonInteractive", "-Command", script])?;
    serde_json::from_str(&output).map_err(|e| e.to_string())
}

/// Opens the uninstaller the app registered. Opens Windows Settings for Store apps and apps where that is not possible.
#[cfg(windows)]
fn uninstall(command: &Value) -> Action {
    match (command[0].as_str(), command[1].as_str()) {
        (Some(path), Some(args)) => Action::new(tr("제거", "Remove"), Kind::Uninstall { path: path.into(), args: args.into() }),
        _ => Action::new(tr("설정에서 제거", "Remove in Settings"), Kind::Uninstall { path: "ms-settings:appsfeatures".into(), args: String::new() }),
    }
}

#[cfg(windows)]
fn apps() -> Result<Found, String> {
    let found = crate::native::apps();
    let icons = crate::icons::Icons::new();
    let mut seen = HashSet::new();
    let mut items = vec![];
    for (key, source) in [("desktop", tr("Windows 앱", "Windows app")), ("store", tr("Store 앱", "Store app"))] {
        for app in found[key].as_array().into_iter().flatten() {
            let (name, version) = (string(&app["name"]), string(&app["version"]));
            if seen.insert((name.clone(), version.clone())) {
                let text = |key: &str| app[key].as_str().unwrap_or_default();
                let icon = icons.file_icon(text("icon")).or_else(|| icons.start_menu_icon(text("appId")));
                items.push((Item {
                    name,
                    version,
                    icon: icon.unwrap_or_default(),
                    detail: string(&app["detail"]),
                    // Some apps write the path with quotes or with /.
                    path: string(&app["path"]).replace('/', r"\").trim_matches(['"', ' ']).trim_end_matches('\\').into(),
                    source: source.into(),
                    date: install_date(text("date")).into(),
                    size: app["size"].as_u64().filter(|s| *s > 0),
                    actions: vec![uninstall(&app["uninstall"])],
                    ..Default::default()
                }, string(&app["appId"])));
            }
        }
    }
    crate::opened::Opened::read().fill(&mut items);
    let items = items.into_iter().map(|(item, _)| item).collect();
    let error = string(&found["storeError"]);
    let mut dev = vec![];
    let wsl_version = string(&found["wslVersion"]);
    if !wsl_version.is_empty() {
        dev.push(Item { name: "WSL".into(), version: wsl_version, detail: tr("Linux용 Windows 하위 시스템", "Windows Subsystem for Linux").into(), source: "WSL".into(), ..Default::default() });
    }
    dev.extend(found["wsl"].as_array().into_iter().flatten().map(|distro| {
        let path = string(&distro["path"]).replace(r"\\?\", "");
        let disk = Path::new(&path).join(string(&distro["disk"]));
        Item {
            name: string(&distro["name"]),
            version: string(&distro["generation"]),
            detail: tr("Linux 배포판", "Linux distribution").into(),
            source: "WSL".into(),
            size: fs::metadata(&disk).ok().map(|m| m.len()),
            date: modified(&disk).into(),
            note: tr("제거하면 배포판 안의 파일이 모두 사라지므로 여기서는 지우지 않습니다.", "Removing a distribution deletes every file inside it, so Knoll does not offer it here."),
            path,
            ..Default::default()
        }
    }));
    Ok(Found { items, dev, warnings: if error.is_empty() { vec![] } else { vec![trf!("Store 앱: {error}", "Store apps: {error}")] } })
}

#[cfg(target_os = "macos")]
fn apps() -> Result<Found, String> {
    let output = run("/usr/sbin/system_profiler", &["SPApplicationsDataType", "-json"])?;
    let found: Value = serde_json::from_str(&output).map_err(|e| e.to_string())?;
    Ok(Found { items: mac_apps(&found, &env::home_dir().unwrap_or_default().join("Applications")), ..Default::default() })
}

/// Keeps only apps the user added. Leaves out tools inside other apps and apps that come with macOS.
#[cfg(any(test, target_os = "macos"))]
fn mac_apps(found: &Value, own: &Path) -> Vec<Item> {
    let apps = found["SPApplicationsDataType"].as_array().into_iter().flatten().filter_map(|app| {
        let path = string(&app["path"]);
        let listed = (path.starts_with("/Applications/") || Path::new(&path).starts_with(own)) && !path.contains(".app/");
        listed.then(|| Item {
            name: string(&app["_name"]),
            version: string(&app["version"]),
            source: tr("Mac 앱", "Mac app").into(),
            date: app["lastModified"].clone(),
            actions: vec![Action::new(tr("제거", "Remove"), Kind::Trash { path: PathBuf::from(&path) })],
            path,
            ..Default::default()
        })
    });
    apps.collect()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn apps() -> Result<Found, String> {
    Err(tr("이 운영체제의 앱 목록은 아직 지원하지 않습니다.", "Listing apps is not supported on this system yet.").into())
}

// ---- CLI packages

fn packages(home: &Path) -> Found {
    let (mut items, mut warnings) = (vec![], vec![]);
    let mut add = |name: &str, output: Option<Result<String, String>>, read: &dyn Fn(&str) -> Vec<Item>| match output {
        Some(Ok(output)) => items.extend(read(&output)),
        Some(Err(e)) => warnings.push(format!("{name}: {e}")),
        None => {}
    };
    // A tool without a remove command either needs administrator rights or has not been verified yet.
    let simple = |source: &'static str, remove: Option<(&'static str, &'static [&'static str])>| {
        move |output: &str| -> Vec<Item> {
            let found = output.lines().filter_map(name_version);
            found
                .map(|(name, version)| Item {
                    actions: remove.and_then(|(program, args)| Action::run(tr("제거", "Remove"), program, args, &name)).into_iter().collect(),
                    name,
                    version,
                    source: source.into(),
                    ..Default::default()
                })
                .collect()
        }
    };
    thread::scope(|s| {
        let npm = s.spawn(|| tool("npm", &["root", "-g"]));
        let pnpm = s.spawn(|| tool("pnpm", &["ls", "-g", "--depth=0", "--json"]));
        let uv = s.spawn(|| tool("uv", &["tool", "list"]));
        let pipx = s.spawn(|| tool("pipx", &["list", "--short"]));
        let cargo = s.spawn(|| tool("cargo", &["install", "--list"]));
        let brew = s.spawn(|| tool("brew", &["list", "--formula", "--versions"]));
        let choco = s.spawn(|| tool("choco", &["list", "--limit-output"]));
        add("npm", npm.join().unwrap_or_else(|_| Some(Err(tr("읽는 중에 오류가 났습니다.", "Something went wrong while reading.").into()))), &|root| npm_packages(Path::new(root.trim())));
        add("pnpm", pnpm.join().unwrap_or_else(|_| Some(Err(tr("읽는 중에 오류가 났습니다.", "Something went wrong while reading.").into()))), &pnpm_packages);
        add("uv", uv.join().unwrap_or_else(|_| Some(Err(tr("읽는 중에 오류가 났습니다.", "Something went wrong while reading.").into()))), &simple("uv", Some(("uv", &["tool", "uninstall"]))));
        add("pipx", pipx.join().unwrap_or_else(|_| Some(Err(tr("읽는 중에 오류가 났습니다.", "Something went wrong while reading.").into()))), &simple("pipx", Some(("pipx", &["uninstall"]))));
        add("cargo", cargo.join().unwrap_or_else(|_| Some(Err(tr("읽는 중에 오류가 났습니다.", "Something went wrong while reading.").into()))), &simple("cargo", Some(("cargo", &["uninstall"]))));
        add("brew", brew.join().unwrap_or_else(|_| Some(Err(tr("읽는 중에 오류가 났습니다.", "Something went wrong while reading.").into()))), &simple("Homebrew", Some(("brew", &["uninstall"]))));
        add("choco", choco.join().unwrap_or_else(|_| Some(Err(tr("읽는 중에 오류가 났습니다.", "Something went wrong while reading.").into()))), &simple("Chocolatey", None));
    });
    if let Some(bun) = json(home.join(".bun/install/global/package.json"))["dependencies"].as_object() {
        items.extend(bun.iter().map(|(name, version)| Item {
            name: name.clone(),
            version: string(version),
            source: "bun".into(),
            actions: Action::run(tr("제거", "Remove"), "bun", &["remove", "-g"], name).into_iter().collect(),
            ..Default::default()
        }));
    }
    let scoop = env::var_os("SCOOP").map_or(home.join("scoop"), PathBuf::from).join("apps");
    items.extend(names_in(&scoop).into_iter().map(|name| Item {
        version: string(&json(scoop.join(&name).join("current/manifest.json"))["version"]),
        path: scoop.join(&name).display().to_string(),
        source: "Scoop".into(),
        actions: Action::run(tr("제거", "Remove"), "scoop", &["uninstall"], &name).filter(|_| name != "scoop").into_iter().collect(),
        name,
        ..Default::default()
    }));
    // A uv tool lives in a folder of the same name.
    let uv = env::var_os("APPDATA").map_or(home.join(".local/share"), PathBuf::from).join("uv/tools");
    for item in items.iter_mut().filter(|i| i.source == "uv") {
        item.path = Some(uv.join(&item.name)).filter(|p| p.is_dir()).map(|p| p.display().to_string()).unwrap_or_default();
    }
    Found { items, warnings, ..Default::default() }
}

fn npm_packages(root: &Path) -> Vec<Item> {
    let folders = names_in(root).into_iter().flat_map(|n| {
        if n.starts_with('@') { names_in(&root.join(&n)).into_iter().map(|c| root.join(&n).join(c)).collect() } else { vec![root.join(n)] }
    });
    let read = folders.map(|path| (json(path.join("package.json")), path)).filter(|(p, _)| p["name"].is_string());
    read.map(|(package, path)| Item {
        name: string(&package["name"]),
        version: string(&package["version"]),
        detail: string(&package["description"]),
        path: path.display().to_string(),
        source: "npm".into(),
        // npm and corepack come with Node.
        actions: Action::run(tr("제거", "Remove"), "npm", &["uninstall", "-g"], package["name"].as_str().unwrap_or_default())
            .filter(|_| !["npm", "corepack"].contains(&package["name"].as_str().unwrap_or_default()))
            .into_iter()
            .collect(),
        ..Default::default()
    })
    .collect()
}

fn pnpm_packages(output: &str) -> Vec<Item> {
    let found: Value = serde_json::from_str(output).unwrap_or_default();
    let groups = found.as_array().into_iter().flatten().filter_map(|g| g["dependencies"].as_object());
    groups
        .flatten()
        .map(|(name, d)| Item {
            name: name.clone(),
            version: string(&d["version"]),
            path: string(&d["path"]),
            source: "pnpm".into(),
            actions: Action::run(tr("제거", "Remove"), "pnpm", &["remove", "-g"], name).into_iter().collect(),
            ..Default::default()
        })
        .collect()
}

// ---- Development environments

fn runtimes(home: &Path) -> Vec<Item> {
    let commands: [(&str, &str, &[&str]); 9] = [
        ("Node.js", "node", &["--version"]),
        ("Bun", "bun", &["--version"]),
        ("Deno", "deno", &["--version"]),
        ("Python", if cfg!(target_os = "macos") { "python3" } else { "python" }, &["--version"]),
        ("Go", "go", &["version"]),
        (".NET SDK", "dotnet", &["--version"]),
        ("Ruby", "ruby", &["--version"]),
        ("PHP", "php", &["--version"]),
        ("Java", "java", &["--version"]),
    ];
    let runtime = |name: String, version, detail: &str, path| Item { name, version, detail: detail.into(), path, source: tr("런타임", "Runtime").into(), ..Default::default() };
    let mut items: Vec<Item> = thread::scope(|s| {
        let running = commands.map(|(name, program, args)| (name, s.spawn(move || tool(program, args))));
        // python on Windows may be an empty stub that leads to the Store. If it cannot report a version, treat it as missing.
        let answered = running.into_iter().filter_map(|(name, output)| Some((name, version_in(&output.join().ok()??.ok()?)?)));
        answered.map(|(name, version)| runtime(name.into(), version, tr("명령줄에서 쓰는 버전", "Version used on the command line"), String::new())).collect()
    });
    let uv = env::var_os("APPDATA").map_or(home.join(".local/share"), PathBuf::from).join("uv/python");
    let rust = env::var_os("RUSTUP_HOME").map_or(home.join(".rustup"), PathBuf::from).join("toolchains");
    for (root, label, detail) in [(uv, "Python", tr("uv로 설치", "Installed by uv")), (rust, "Rust", tr("rustup 툴체인", "rustup toolchain"))] {
        for folder in names_in(&root).into_iter().map(|n| root.join(n)).filter(|p| p.is_dir() && !p.is_symlink()) {
            let name = base_name(&folder);
            if name.starts_with('.') {
                continue;
            }
            let version = name.split('-').find(|p| p.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(name.split('-').next().unwrap_or_default());
            items.push(runtime(label.into(), version.into(), detail, folder.display().to_string()));
        }
    }
    items
}

fn vscode_extensions(home: &Path) -> Vec<Item> {
    let root = home.join(".vscode/extensions");
    let listed = json(root.join("extensions.json"));
    let read = listed.as_array().into_iter().flatten().filter_map(|e| {
        let id = e["identifier"]["id"].as_str()?;
        let path = root.join(e["relativeLocation"].as_str()?);
        let package = json(path.join("package.json"));
        let name = package["displayName"].as_str().filter(|n| !n.starts_with('%')).unwrap_or(id);
        Some(Item {
            name: name.into(),
            version: string(&e["version"]),
            detail: package["description"].as_str().filter(|d| !d.starts_with('%')).unwrap_or(id).into(),
            path: path.display().to_string(),
            source: tr("VS Code 확장", "VS Code extension").into(),
            date: e["metadata"]["installedTimestamp"].clone(),
            actions: Action::run(tr("제거", "Remove"), "code", &["--uninstall-extension"], id).into_iter().collect(),
            ..Default::default()
        })
    });
    read.collect()
}

// ---- Values filled in after the list is shown

static WALKING: Mutex<()> = Mutex::new(());
static STOP: AtomicBool = AtomicBool::new(false);

/// While sizes are being measured the folders are open and Windows refuses to move them. Stops the measurement and prevents a new one while the returned value is held.
pub fn pause_sizes() -> MutexGuard<'static, ()> {
    STOP.store(true, Ordering::Relaxed);
    let guard = WALKING.lock().unwrap_or_else(|e| e.into_inner());
    STOP.store(false, Ordering::Relaxed);
    guard
}

fn in_section<'a>(inventory: &'a Inventory, id: &'static str) -> impl Iterator<Item = &'a self::Item> {
    inventory.sections.iter().filter(move |s| s.id == id).flat_map(|s| &s.items)
}

/// Bytes by path. Development environments have large caches and take long, so the rest is sent first.
pub fn sizes(inventory: &Inventory, mut ready: impl FnMut(HashMap<String, u64>)) {
    let _walking = WALKING.lock().unwrap_or_else(|e| e.into_inner());
    // An app inside another app, such as a game in the Steam folder, is listed on its own, so subtract it from the outer app.
    let apps: HashSet<PathBuf> =
        in_section(inventory, "apps").filter(|i| !i.path.is_empty()).map(|i| lower(Path::new(&i.path))).collect();
    for ids in [&["apps", "packages", "skills", "plugins"][..], &["dev"]] {
        let paths: Vec<&str> = ids
            .iter()
            .flat_map(|id| in_section(inventory, id))
            .filter(|i| i.size.is_none() && !i.path.is_empty())
            .map(|i| i.path.as_str())
            .collect();
        let next = AtomicUsize::new(0);
        let measure = || {
            let mut sizes = vec![];
            while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                // A folder that was interrupted is only partly counted, so drop it.
                let Some(size) = folder_size(Path::new(path), &apps) else { break };
                // A folder we may not read comes out as 0, so leave it unknown.
                if size > 0 {
                    sizes.push((path.to_string(), size));
                }
            }
            sizes
        };
        ready(thread::scope(|s| {
            let workers: Vec<_> = (0..8).map(|_| s.spawn(measure)).collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
        }));
        if STOP.load(Ordering::Relaxed) {
            return;
        }
    }
}

/// By plugin path: (tokens used per session, hooks)
pub fn plugin_extras(inventory: &Inventory) -> HashMap<String, (String, String)> {
    thread::scope(|s| {
        let details: Vec<_> = in_section(inventory, "plugins")
            .filter_map(|p| match &p.actions.first()?.kind {
                Kind::Run { args, .. } => Some((p.path.clone(), args.last()?.clone())),
                _ => None,
            })
            .map(|(path, id)| (path, s.spawn(move || tool("claude", &["plugin", "details", &id]))))
            .collect();
        let read = details.into_iter();
        read.filter_map(|(path, output)| Some((path, plugin_details(&output.join().ok()??.ok()?)))).collect()
    })
}

// shortcut: files shared through hard links are counted in full, so a uv virtual environment may free less than shown.
fn lower(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

pub fn folder_size(dir: &Path, skip: &HashSet<PathBuf>) -> Option<u64> {
    let mut entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.try_fold(0, |sum, e| {
        if STOP.load(Ordering::Relaxed) {
            return None;
        }
        Some(sum + match e.file_type() {
            Ok(t) if t.is_dir() && skip.contains(&lower(&e.path())) => 0,
            Ok(t) if t.is_dir() => folder_size(&e.path(), skip)?,
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
    })
}

// ---- Skills, plugins, MCP

/// Where a skill was found. This decides how it can be cleaned up.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    /// A folder the user added directly
    Own,
    Managed(&'static str),
}

fn skills(home: &Path, plugins: &[Item], projects: &[Item]) -> Vec<Item> {
    let usage = &json(home.join(".claude.json"))["skillUsage"];
    let mut found: Vec<Item> = vec![];
    let mut links: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut own: HashSet<String> = HashSet::new();
    // prefix is the start of the name in Claude Code's usage records. It is None for places without records, such as Codex.
    let mut scan = |root: PathBuf, source: &str, off: bool, prefix: Option<&str>, origin: Origin| {
        // Some plugins are a single skill, with the folder itself as the skill.
        let children = names_in(&root).into_iter().filter(|n| !n.starts_with('.')).map(|n| root.join(n));
        for dir in std::iter::once(root.clone()).chain(children) {
            // Junctions and symbolic links are checked by path too, and the same real location is counted once.
            let Ok(file) = fs::canonicalize(dir.join("SKILL.md")) else { continue };
            let path = file.parent().unwrap_or(&file).display().to_string().replace(r"\\?\", "");
            if origin == Origin::Own && dir != root {
                if dir.is_symlink() {
                    links.entry(path.clone()).or_default().push(dir.components().collect());
                } else {
                    own.insert(path.clone());
                }
            }
            if let Some(known) = found.iter_mut().find(|k| k.path == path) {
                if !known.source.split(", ").any(|s| s == source) {
                    known.source += &format!(", {source}");
                }
                continue;
            }
            let (name, detail) = frontmatter(&text(&file));
            let name = if name.is_empty() { base_name(&dir) } else { name };
            found.push(Item {
                usage: prefix.map(|p| {
                    let used = &usage[format!("{p}{name}")];
                    Usage { count: used["usageCount"].as_u64().unwrap_or(0), last: used["lastUsedAt"].as_u64().unwrap_or(0) }
                }),
                name,
                detail,
                path,
                source: source.into(),
                date: modified(&file).into(),
                off,
                note: if let Origin::Managed(note) = origin { note } else { "" },
                ..Default::default()
            });
        }
    };
    scan(home.join(".claude/skills"), "Claude", false, Some(""), Origin::Own);
    scan(home.join(".agents/skills"), tr("공용(.agents)", "Shared (.agents)"), false, None, Origin::Own);
    scan(home.join(".codex/skills"), "Codex", false, None, Origin::Own);
    scan(home.join(".codex/skills/.system"), tr("Codex 기본", "Built into Codex"), false, None, Origin::Managed(tr("Codex가 설치하고 관리하는 스킬입니다.", "Codex installs and manages this skill.")));
    let synced = home.join(".claude/skills/synced");
    for account in names_in(&synced) {
        let note = tr("claude.ai 계정에서 가져온 스킬이라 여기서 지워도 다시 생길 수 있습니다. claude.ai 설정에서 꺼 주세요.", "This skill is synced from your claude.ai account and may come back if removed here. Turn it off in claude.ai settings.");
        scan(synced.join(account), tr("claude.ai 동기화", "Synced from claude.ai"), false, Some("anthropic-skills:"), Origin::Managed(note));
    }
    for plugin in plugins {
        let root = Path::new(&plugin.path);
        let declared = &json(root.join(".claude-plugin/plugin.json"))["skills"];
        let declared = declared.as_array().cloned().unwrap_or_else(|| vec![declared.clone()]);
        let folders: BTreeSet<&str> = declared.iter().filter_map(Value::as_str).chain(["skills"]).collect();
        for folder in folders {
            let note = tr("플러그인에 든 스킬이라 따로 지울 수 없습니다. 플러그인을 끄거나 제거해 주세요.", "This skill is part of a plugin and cannot be removed alone. Turn off or remove the plugin.");
            let prefix = format!("{}:", plugin.name);
            scan(root.join(folder), &trf!("플러그인 {}", "Plugin {}", plugin.name), plugin.off, Some(&prefix), Origin::Managed(note));
        }
    }
    for project in projects {
        let root = Path::new(&project.path).join(".claude/skills");
        scan(root, &trf!("프로젝트 {}", "Project {}", project.name), false, Some(""), Origin::Managed(tr("프로젝트 안에 든 스킬입니다.", "This skill is stored inside a project.")));
    }
    for item in &mut found {
        // For a linked skill, remove only the link and leave the original alone.
        if let Some(paths) = links.remove(&item.path) {
            item.actions.push(Action::new(tr("연결 해제", "Unlink"), Kind::Unlink { paths }));
        } else if own.contains(&item.path) {
            item.actions.push(Action::new(tr("제거", "Remove"), Kind::Trash { path: PathBuf::from(&item.path) }));
        }
    }
    found
}

fn plugins(home: &Path) -> Vec<Item> {
    let enabled = &json(home.join(".claude/settings.json"))["enabledPlugins"];
    let installed = json(home.join(".claude/plugins/installed_plugins.json"));
    let mut items = vec![];
    for (id, installs) in installed["plugins"].as_object().into_iter().flatten() {
        for install in installs.as_array().into_iter().flatten().filter(|i| i["installPath"].is_string()) {
            let path = string(&install["installPath"]);
            let off = enabled[id] == false;
            // For a project-scoped plugin, the command must run in that folder.
            let user = install["scope"] == "user";
            let toggle = if off { (tr("켜기", "Turn on"), "enable") } else { (tr("끄기", "Turn off"), "disable") };
            let actions = [
                Action::run(toggle.0, "claude", &["plugin", toggle.1, "--scope", "user"], id),
                Action::run(tr("제거", "Remove"), "claude", &["plugin", "uninstall", "--keep-data", "--scope", "user"], id),
            ];
            items.push(Item {
                name: id.split('@').next().unwrap_or_default().into(),
                version: string(&install["version"]),
                detail: string(&json(Path::new(&path).join(".claude-plugin/plugin.json"))["description"]),
                source: tr("Claude 플러그인", "Claude plugin").into(),
                date: install.get("lastUpdated").unwrap_or(&install["installedAt"]).clone(),
                actions: actions.into_iter().flatten().filter(|_| user).collect(),
                note: if user { "" } else { tr("특정 프로젝트에만 설치된 플러그인입니다. 그 프로젝트에서 제거해 주세요.", "This plugin is installed for one project only. Remove it from that project.") },
                off,
                path,
                ..Default::default()
            });
        }
    }
    items
}

/// MCP settings may hold tokens, so read only the server names.
fn mcp(home: &Path, plugins: &[Item], projects: &[Item]) -> Vec<Item> {
    let mut items = vec![];
    let mut add = |names: Vec<String>, source: String, off: bool| {
        items.extend(names.into_iter().map(|name| Item { name, source: source.clone(), off, ..Default::default() }))
    };
    let claude = json(home.join(".claude.json"));
    add(keys(&claude["mcpServers"]), "Claude".into(), false);
    for (path, project) in claude["projects"].as_object().into_iter().flatten() {
        add(keys(&project["mcpServers"]), trf!("Claude 프로젝트 {}", "Claude project {}", base_name(Path::new(path))), false);
    }
    let codex: toml::Table = text(home.join(".codex/config.toml")).parse().unwrap_or_default();
    let servers = codex.get("mcp_servers").and_then(|s| s.as_table());
    add(servers.into_iter().flat_map(|s| s.keys().cloned()).collect(), "Codex".into(), false);
    for plugin in plugins {
        let root = Path::new(&plugin.path);
        let file = json(root.join(".mcp.json"));
        let mut names: BTreeSet<String> = keys(file.get("mcpServers").unwrap_or(&file)).into_iter().collect();
        names.extend(keys(&json(root.join(".claude-plugin/plugin.json"))["mcpServers"]));
        add(names.into_iter().collect(), trf!("플러그인 {}", "Plugin {}", plugin.name), plugin.off);
    }
    for project in projects {
        let file = json(Path::new(&project.path).join(".mcp.json"));
        add(keys(&file["mcpServers"]), trf!("프로젝트 {}", "Project {}", project.name), false);
    }
    items
}

// ---- Projects

const MANIFESTS: [(&str, &str); 10] = [
    ("package.json", "JavaScript"),
    ("Cargo.toml", "Rust"),
    ("pyproject.toml", "Python"),
    ("requirements.txt", "Python"),
    ("go.mod", "Go"),
    ("pom.xml", "Java"),
    ("build.gradle", "Java/Kotlin"),
    ("build.gradle.kts", "Java/Kotlin"),
    ("pubspec.yaml", "Flutter"),
    ("CMakeLists.txt", "C/C++"),
];
/// Opening these folders on a Mac brings up a window asking for access to photos and music.
const MEDIA: [&str; 3] = ["Pictures", "Music", "Movies"];
const SKIP: [&str; 15] = [
    "node_modules", "AppData", "Library", "Applications", "venv", "__pycache__", "dist", "build", "target",
    "$RECYCLE.BIN", "System Volume Information", "Windows", "Program Files", "Program Files (x86)", "ProgramData",
];
// shortcut: searches only 5 levels below the home folder. For deeper projects, pass their folder as an argument.
const MAX_DEPTH: usize = 5;

/// Projects, and the rebuildable folders found in and around them (virtual environments, node_modules, target)
fn projects<'a>(roots: impl Iterator<Item = &'a PathBuf>) -> (Vec<Item>, Vec<Item>) {
    // The folders left and the number being read now. Folder sizes vary a lot, so workers take them one at a time.
    let start: Vec<Folder> = roots.map(|r| Folder { path: std::path::absolute(r).unwrap_or(r.clone()), depth: 0, inside: None }).collect();
    let (left, found) = (Mutex::new((start, 0usize)), Mutex::new((vec![], vec![])));
    thread::scope(|s| {
        for _ in 0..thread::available_parallelism().map_or(4, |n| n.get().min(8)) {
            s.spawn(|| {
                let (mut projects, mut folders) = (vec![], vec![]);
                loop {
                    let next = {
                        let mut left = left.lock().unwrap_or_else(|e| e.into_inner());
                        let next = left.0.pop();
                        left.1 += usize::from(next.is_some());
                        if next.is_none() && left.1 == 0 {
                            break;
                        }
                        next
                    };
                    let Some(folder) = next else {
                        thread::sleep(Duration::from_micros(200));
                        continue;
                    };
                    // Even if one folder panics, the count below must go down or the other workers never finish.
                    let read = AssertUnwindSafe(|| walk(&folder, &mut projects, &mut folders));
                    let inner = catch_unwind(read).unwrap_or_default();
                    let mut left = left.lock().unwrap_or_else(|e| e.into_inner());
                    left.0.extend(inner);
                    left.1 -= 1;
                }
                let mut found = found.lock().unwrap_or_else(|e| e.into_inner());
                found.0.append(&mut projects);
                found.1.append(&mut folders);
            });
        }
    });
    let (mut found, mut folders) = found.into_inner().unwrap_or_else(|e| e.into_inner());
    for items in [&mut found, &mut folders] {
        items.sort_by(|a, b| a.path.cmp(&b.path));
        items.dedup_by(|a, b| a.path == b.path);
    }
    (found, folders)
}

struct Folder {
    path: PathBuf,
    depth: usize,
    /// The project this folder belongs to
    inside: Option<PathBuf>,
}

/// Reads one folder and returns the subfolders still to read.
fn walk(folder: &Folder, found: &mut Vec<Item>, folders: &mut Vec<Item>) -> Vec<Folder> {
    let Folder { path: dir, depth, inside } = folder;
    let entries: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().collect();
    let files: HashSet<String> = entries.iter().map(|e| e.file_name().to_string_lossy().into()).collect();
    // A submodule is part of its parent project, so it is not counted separately.
    let git = files.contains(".git") && !text(dir.join(".git")).replace('\\', "/").contains("/modules/");
    let manifest = MANIFESTS.iter().any(|(f, _)| files.contains(*f));
    let project = *depth > 0 && (git || (manifest && inside.is_none()));
    if project {
        found.push(describe(dir, &files));
    }
    let inside = if project { Some(dir) } else { inside.as_ref() };
    if *depth >= MAX_DEPTH {
        return vec![];
    }
    let mut inner = vec![];
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        // file_type does not follow junctions, so there are no loops.
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if let Some(folder) = rebuildable(&entry.path(), &name, &files, inside.unwrap_or(dir)) {
            folders.push(folder);
        } else if cfg!(target_os = "macos") && (name.ends_with(".app") || name.ends_with(".photoslibrary") || (*depth == 0 && MEDIA.contains(&name.as_str()))) {
            continue;
        } else if !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
            inner.push(Folder { path: entry.path(), depth: depth + 1, inside: inside.cloned() });
        }
    }
    inner
}

/// Whether the project can rebuild this folder after it is deleted.
fn rebuildable(path: &Path, name: &str, siblings: &HashSet<String>, project: &Path) -> Option<Item> {
    let (source, version) = if path.join("pyvenv.cfg").is_file() {
        let config = text(path.join("pyvenv.cfg"));
        let version = config.lines().find(|l| l.starts_with("version")).and_then(version_in).unwrap_or_default();
        (tr("가상 환경", "Virtual environment"), format!("Python {version}"))
    } else if name == "node_modules" && siblings.contains("package.json") {
        (tr("의존성 폴더", "Dependencies"), String::new())
    } else if name == "target" && siblings.contains("Cargo.toml") {
        (tr("빌드 결과", "Build output"), String::new())
    } else {
        return None;
    };
    Some(Item {
        name: path.strip_prefix(project.parent()?).ok()?.display().to_string().replace('\\', "/"),
        version,
        path: path.display().to_string(),
        source: source.into(),
        date: modified(path).into(),
        actions: vec![Action::new(tr("제거", "Remove"), Kind::Trash { path: path.to_path_buf() })],
        ..Default::default()
    })
}

/// Files that development tools have downloaded. Only the default locations are checked.
pub fn caches(home: &Path) -> Vec<Item> {
    #[cfg(not(target_os = "macos"))]
    let (local, npm, pnpm, yarn, uv, pip) = (env::var_os("LOCALAPPDATA").map_or(home.join(".cache"), PathBuf::from), "npm-cache", "pnpm/store", "Yarn/Cache", "uv/cache", "pip/Cache");
    // When joined to local, an absolute path is used as is.
    #[cfg(target_os = "macos")]
    let (local, npm, pnpm, yarn, uv, pip) = (home.join("Library/Caches"), home.join(".npm/_cacache"), home.join("Library/pnpm/store"), "Yarn", home.join(".cache/uv"), "pip");
    let places = [
        ("npm", local.join(npm)),
        ("pnpm", local.join(pnpm)),
        ("Yarn", local.join(yarn)),
        ("Bun", home.join(".bun/install/cache")),
        ("uv", local.join(uv)),
        ("pip", local.join(pip)),
        ("Cargo", home.join(".cargo/registry")),
        ("Go", local.join("go-build")),
        ("Gradle", home.join(".gradle/caches")),
        ("NuGet", home.join(".nuget/packages")),
        (tr("Playwright 브라우저", "Playwright browser"), local.join("ms-playwright")),
    ];
    let found = places.into_iter().filter(|(_, path)| path.is_dir() && !path.is_symlink());
    found
        .map(|(tool, path)| {
            let path: PathBuf = path.components().collect();
            Item {
                name: trf!("{tool} 캐시", "{tool} cache"),
                path: path.display().to_string(),
                source: tr("캐시", "Cache").into(),
                note: if ["pnpm", "Bun", "uv"].contains(&tool) {
                    tr("설치된 폴더와 같은 파일을 함께 쓰는 도구라서, 제거해도 실제로 늘어나는 공간은 표시된 용량보다 작을 수 있습니다.", "This tool shares files between the cache and installed folders, so removing it may free less space than shown.")
                } else {
                    ""
                },
                date: modified(&path).into(),
                actions: vec![Action::new(tr("제거", "Remove"), Kind::Trash { path })],
                ..Default::default()
            }
        })
        .collect()
}

fn describe(path: &Path, files: &HashSet<String>) -> Item {
    let mut kinds: Vec<&str> = MANIFESTS.iter().filter(|(f, _)| files.contains(*f)).map(|(_, kind)| *kind).collect();
    kinds.dedup();
    let mut git = files.contains(".git").then(|| path.join(".git"));
    let mut worktree = false;
    if let Some(file) = git.clone().filter(|g| g.is_file()) {
        git = text(file).lines().find_map(|l| l.strip_prefix("gitdir:")).map(|target| path.join(target.trim()));
        worktree = git.as_ref().is_some_and(|g| g.components().any(|c| c.as_os_str() == "worktrees"));
    }
    let source = match &git {
        None => tr("Git 없음", "No Git").into(),
        Some(_) if worktree => tr("Git 작업 트리", "Git worktree").into(),
        Some(git) => match remote_label(&text(git.join("config"))) {
            remote if remote.is_empty() => tr("Git (원격 없음)", "Git (no remote)").into(),
            remote => remote,
        },
    };
    let mut detail = string(&json(path.join("package.json"))["description"]);
    if detail.is_empty() {
        let readme = files.iter().find(|f| ["readme", "readme.md", "readme.txt"].contains(&f.to_lowercase().as_str()));
        detail = readme.map(|f| intro(&text(path.join(f)))).unwrap_or_default();
    }
    let git_times = git.iter().flat_map(|g| [modified(g.join("logs/HEAD")), modified(g.join("index"))]);
    Item {
        name: base_name(path),
        version: kinds.join(", "),
        detail,
        path: path.display().to_string(),
        source,
        date: git_times.chain([modified(path)]).max().into(),
        ..Default::default()
    }
}

/// The first sentence of the README, without headings and code blocks
fn intro(readme: &str) -> String {
    let mut code = false;
    let line = readme.lines().map(str::trim).find(|l| {
        let fence = l.starts_with("```");
        code ^= fence;
        !code && !fence && l.starts_with(char::is_alphanumeric)
    });
    line.unwrap_or_default().chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_commands_are_ended_with_their_children() {
        let file = env::temp_dir().join(format!("knoll-late-{}.txt", std::process::id()));
        // If the inner shell survives when the outer one is ended, the file appears.
        #[cfg(windows)]
        let mut command = Command::new("cmd");
        #[cfg(windows)]
        command.args(["/C", "cmd /C ping -n 4 127.0.0.1 >nul & cmd /C echo x>"]).arg(&file);
        #[cfg(unix)]
        let mut command = Command::new("/bin/sh");
        #[cfg(unix)]
        command.args(["-c", "(sleep 3; echo x > \"$0\") & wait"]).arg(&file);
        let start = std::time::Instant::now();
        assert!(finish(command, Duration::from_millis(500), None).is_err() && start.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_secs(4));
        assert!(!file.exists());
    }

    #[test]
    fn mac_shell_answers_and_app_lists_are_read() {
        assert_eq!(path_after_mark("환영합니다\nknoll-path\n/opt/homebrew/bin:/usr/bin\n"), Some("/opt/homebrew/bin:/usr/bin"));
        assert_eq!((path_after_mark("knoll-path\n"), path_after_mark("오류")), (None, None));
        let app = |name: &str, path: &str| serde_json::json!({ "_name": name, "path": path, "version": "1.2", "lastModified": "2026-01-02T03:04:05Z" });
        let found = serde_json::json!({ "SPApplicationsDataType": [
            app("Firefox", "/Applications/Firefox.app"), app("Mine", "/Users/a/Applications/Mine.app"),
            app("Instruments", "/Applications/Xcode.app/Contents/Applications/Instruments.app"), app("Mail", "/System/Applications/Mail.app"),
        ] });
        let names: Vec<String> = mac_apps(&found, Path::new("/Users/a/Applications")).into_iter().map(|a| a.name).collect();
        assert_eq!(names, ["Firefox", "Mine"]);
    }

    #[test]
    fn one_broken_section_becomes_a_warning() {
        let mut warnings = vec![];
        let broken = thread::spawn(|| -> Vec<u8> { std::panic::resume_unwind(Box::new(())) }).join();
        assert!(joined(broken, "앱", &mut warnings).is_empty() && warnings.len() == 1);
    }

    #[test]
    fn finds_projects_and_skips_dependencies() {
        let root = env::temp_dir().join(format!("knoll-test-{}", std::process::id()));
        for dir in ["repo/.git", "repo/node_modules/dep/.git", "plain/node_modules", "plain/.venv", "empty/target", "repo/nested/.git", "repo/module", "repo/part", "tree", "plain/sub", "empty"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("tree/.git"), "gitdir: ../repo/.git/worktrees/tree").unwrap();
        fs::write(root.join("repo/module/.git"), "gitdir: ../.git/modules/module").unwrap();
        fs::write(root.join("repo/part/package.json"), "{}").unwrap();
        fs::write(root.join("plain/package.json"), r#"{"description":"설명"}"#).unwrap();
        fs::write(root.join("plain/sub/package.json"), "{}").unwrap();
        fs::write(root.join("plain/.venv/pyvenv.cfg"), "home = x\nversion_info = 3.12.4\n").unwrap();
        let (mut found, mut folders) = projects([root.clone()].iter());
        fs::remove_dir_all(&root).unwrap();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["nested", "plain", "repo", "tree"]);
        folders.sort_by(|a, b| a.name.cmp(&b.name));
        // node_modules and target without a package.json or Cargo.toml next to them are not treated as rebuildable.
        assert_eq!(folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["plain/.venv", "plain/node_modules"]);
        assert_eq!(folders[0].version, "Python 3.12.4");
        assert_eq!(found[1].detail, "설명");
        assert_eq!(found[3].source, "Git 작업 트리");
    }

    #[test]
    fn intro_skips_headings_and_code() {
        assert_eq!(intro("# 제목\n```\nuv sync\n```\n\n첫 문장이다.\n"), "첫 문장이다.");
    }

    #[test]
    fn size_leaves_out_apps_inside_another_app() {
        let root = env::temp_dir().join(format!("knoll-size-{}", std::process::id()));
        fs::create_dir_all(root.join("Game")).unwrap();
        fs::write(root.join("client"), "12345").unwrap();
        fs::write(root.join("Game/data"), "123").unwrap();
        let all = folder_size(&root, &HashSet::new());
        let outer = folder_size(&root, &HashSet::from([lower(&root.join("Game"))]));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!((all, outer), (Some(8), Some(5)));
    }
}
