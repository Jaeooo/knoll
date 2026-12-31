#![windows_subsystem = "windows"]

mod actions;
mod advice;
mod changes;
mod collect;
mod history;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod job;
mod lang;
mod log;
#[cfg(target_os = "macos")]
mod menu;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod opened;
mod parse;
mod saved;
#[cfg(windows)]
mod perf;
#[cfg(windows)]
mod system;
mod usage;

use crate::lang::tr;
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::HashMap, env, path::PathBuf, sync::{Arc, Mutex}, thread};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Theme, WindowBuilder},
};
use wry::{WebContext, WebViewBuilder, http::Response};

const PAGE: &str = include_str!("page.html");
static OPENED: AtomicBool = AtomicBool::new(false);

fn main() {
    #[cfg(windows)]
    {
        use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
        // DLLs loaded by bare name while running are also searched for in System32 only.
        // SAFETY: changes only this process's search order, before any other thread exists.
        let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    }
    log::start();
    #[cfg(windows)]
    if env::args().nth(1).as_deref() == Some("--collect") {
        let seconds = env::args().nth(2).and_then(|s| s.parse().ok()).filter(|s| *s > 0).unwrap_or(60);
        return perf::collect(std::time::Duration::from_secs(seconds));
    }
    // The installer calls this before removing the app.
    #[cfg(windows)]
    if env::args().nth(1).as_deref() == Some("--uninstall") {
        std::process::exit(perf::remove().is_err().into());
    }
    let (flags, roots): (Vec<_>, Vec<_>) = env::args().skip(1).partition(|a| a == "--json");
    let roots: Vec<PathBuf> = roots.into_iter().map(PathBuf::from).collect();
    if !flags.is_empty() {
        let inventory = collect::collect(&roots);
        let mut sizes = HashMap::new();
        collect::sizes(&inventory, |batch| sizes.extend(batch));
        #[cfg(windows)]
        let perf = perf::view();
        #[cfg(not(windows))]
        let perf = ();
        println!("{}", json(&(&inventory, serde_json::json!({ "sizes": sizes, "plugins": collect::plugin_extras(&inventory), "usage": usage::usage(), "perf": perf }))));
    } else if let Err(e) = open_window(roots) {
        show_error(&lang::trf!("창을 열지 못했습니다. Windows에서는 Microsoft Edge WebView2 런타임이 필요합니다.\n\n{e}", "Could not open the window. On Windows, Knoll needs the Microsoft Edge WebView2 Runtime.\n\n{e}"));
    }
}

/// Runs slow work on its own thread. If it panics, tells the page so that it does not wait forever.
fn guarded<S: Fn(String) + Send + Sync + 'static>(send: S, work: impl FnOnce(&S) + Send + 'static) {
    thread::spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&send))).is_err() {
            send("crashed()".into());
        }
    });
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("a list always converts to JSON")
}

/// The page picks its language from the html lang. On a Mac, the English name of the trash and the location of the record files differ.
fn page(english: bool, mac: bool) -> String {
    let mut page = PAGE.to_string();
    if english {
        page = page.replacen("lang=\"ko\"", "lang=\"en\"", 1);
    }
    if mac {
        page = page.replace("Recycle Bin", "Trash").replace(r"%LOCALAPPDATA%\\Knoll\\knoll.log", "~/Library/Application Support/Knoll/knoll.log");
    }
    page
}

fn open_window(roots: Vec<PathBuf>) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    thread::spawn(perf::update);
    let event_loop = EventLoopBuilder::<String>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let _menu = menu::install()?;
    let builder = WindowBuilder::new()
        .with_title("Knoll")
        .with_inner_size(LogicalSize::new(1200.0, 820.0))
        .with_min_inner_size(LogicalSize::new(480.0, 400.0));
    #[cfg(windows)]
    let builder = {
        use tao::{platform::windows::IconExtWindows, window::Icon};
        builder.with_window_icon(Icon::from_resource(1, None).ok()) // The icon added by build.rs
    };
    let window = builder.build(&event_loop)?;
    #[cfg(windows)]
    paint_frame(&window, window.theme());
    let background = if window.theme() == Theme::Dark { (18, 18, 18, 255) } else { (255, 255, 255, 255) };
    let proxy = event_loop.create_proxy();
    let actions = Arc::new(Mutex::new(HashMap::new()));
    let known: Arc<Mutex<Option<Arc<advice::Known>>>> = Arc::default();
    // Without this, a data folder appears next to the executable.
    let mut context = WebContext::new(log::folder());
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color(background)
        .with_custom_protocol("app".into(), |_, request| {
            let (kind, body): (_, Cow<'static, [u8]>) = match request.uri().path() {
                "/font.woff2" => ("font/woff2", include_bytes!("../assets/PretendardVariable.woff2").as_slice().into()),
                _ => ("text/html; charset=utf-8", page(lang::english(), cfg!(target_os = "macos")).into_bytes().into()),
            };
            Response::builder().header("Content-Type", kind).body(body).expect("the headers are fixed, so this cannot fail")
        })
        // Shows only the page inside the executable. On Windows, app: becomes http://app.localhost.
        .with_navigation_handler(|url| url.starts_with("app://localhost/") || url.starts_with("http://app.localhost/"))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_url("app://localhost/")
        .with_ipc_handler(move |request| {
            let (proxy, roots, actions) = (proxy.clone(), roots.clone(), actions.clone());
            let known = known.clone();
            let send = move |script: String| {
                let _ = proxy.send_event(script);
            };
            if request.body() == "scan" {
                guarded(send, move |send| {
                    let folder = log::folder();
                    // Shown only for the first read after the window opens. On later reads the page already has a list.
                    if !OPENED.swap(true, Ordering::Relaxed)
                        && let Some(saved) = folder.as_deref().and_then(saved::load)
                    {
                        send(format!("earlier({})", json(&saved)));
                    }
                    let inventory = collect::collect(&roots);
                    *actions.lock().unwrap_or_else(|e| e.into_inner()) = inventory.actions();
                    send(format!("render({})", json(&inventory)));
                    if let Some(folder) = &folder {
                        history::settle(folder, &inventory);
                        send(format!("cleaned({})", json(&history::list(folder))));
                    }
                    let mut all = HashMap::new();
                    let plugins = thread::scope(|s| {
                        let plugins = s.spawn(|| {
                            let plugins = collect::plugin_extras(&inventory);
                            send(format!("fill({{}}, {})", json(&plugins)));
                            plugins
                        });
                        collect::sizes(&inventory, |sizes| {
                            send(format!("fill({}, {{}})", json(&sizes)));
                            all.extend(sizes);
                        });
                        plugins.join().unwrap_or_default()
                    });
                    if let Some(folder) = folder {
                        send(format!("changed({})", json(&changes::record(&folder, &inventory, &all, history::now()))));
                        saved::save(&folder, &inventory, &all, &plugins);
                    }
                    *known.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(advice::Known { inventory, sizes: all, plugins }));
                });
            } else if let Some(command) = request.body().strip_prefix("perf").filter(|_| cfg!(windows)) {
                #[cfg(not(windows))]
                let _ = command;
                #[cfg(windows)]
                {
                    let command = command.to_string();
                    guarded(send, move |send| {
                        if let Some(day) = command.strip_prefix(":hours:").and_then(|d| d.parse::<i64>().ok()) {
                            return send(format!("perfHours({day}, {})", json(&perf::hours(day))));
                        }
                        if let Some(at) = command.strip_prefix(":moment:").and_then(|t| t.parse::<i64>().ok()) {
                            return send(format!("perfMoment({at}, {})", json(&perf::moment(at))));
                        }
                        // Without a name, this is a request to read the history.
                        if let Some(name) = command.strip_prefix(':') {
                            send(format!("perfDone({})", json(&perf::command(name).err())));
                        }
                        send(format!("perf({})", json(&perf::view())));
                    });
                }
            } else if let Some((preview, request)) = request.body().strip_prefix("advice:").and_then(|b| b.split_once(':')).and_then(|(kind, body)| Some((kind == "preview", serde_json::from_str::<advice::Request>(body).ok()?))) {
                guarded(send, move |send| {
                    #[cfg(windows)]
                    let (performance, moment) = (perf::view(), request.moment.map_or(serde_json::Value::Null, perf::moment));
                    #[cfg(not(windows))]
                    let (performance, moment) = (serde_json::Value::Null, serde_json::Value::Null);
                    // Release the lock right away, so that a new list can be stored while waiting for the answer.
                    let list = known.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let Some(list) = list else {
                        return send(format!("advised(null, {})", json(&tr("목록을 다 읽은 뒤에 다시 눌러 주세요.", "Try again once the list has been read."))));
                    };
                    if preview {
                        send(format!("advicePreview({})", json(&advice::letter(&list, &request, &performance, &moment).0)));
                    } else {
                        let answer = advice::ask(&list, &request, &performance, &moment);
                        send(format!("advised({}, {})", json(&answer.as_ref().ok()), json(&answer.as_ref().err())));
                    }
                });
            } else if request.body() == "usage" {
                guarded(send, |send| {
                    let items = usage::usage();
                    send(format!("used({})", json(&items)));
                    if let Some(folder) = log::folder() {
                        saved::save_usage(&folder, &items);
                    }
                });
            } else if let Some((at, number)) = request.body().strip_prefix("left:").and_then(|b| b.split_once(':')).and_then(|(at, n)| Some((at.parse::<u64>().ok()?, n.parse::<usize>().ok()?))) {
                guarded(send, move |_| {
                    if let Some(folder) = log::folder() {
                        history::open_left(&folder, at, number);
                    }
                });
            } else if let Some(at) = request.body().strip_prefix("undo:").and_then(|at| at.parse::<u64>().ok()) {
                guarded(send, move |send| {
                    let Some(folder) = log::folder() else { return };
                    let result = history::restore(&folder, at);
                    send(format!("cleaned({})", json(&history::list(&folder))));
                    send(format!("undone({})", json(&result.err())));
                });
            } else if let Some(ids) = request.body().strip_prefix("act:").and_then(|ids| ids.split(',').map(|id| id.parse::<u64>().ok()).collect::<Option<Vec<_>>>()) {
                guarded(send, move |send| {
                    // Take it out of the map, so that the same action cannot run twice.
                    let picked: Vec<Option<(actions::Action, history::Done)>> = {
                        let mut actions = actions.lock().unwrap_or_else(|e| e.into_inner());
                        ids.iter().map(|id| actions.remove(id)).collect()
                    };
                    let sizes = known.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let several = picked.len() > 1;
                    let _paused = collect::pause_sizes();
                    // If one fails, still do the rest.
                    let errors: Vec<String> = picked.into_iter().filter_map(|picked| {
                        let Some((action, done)) = picked.filter(|(a, _)| !several || history::what(a) != "uninstall") else { return Some(tr("목록이 바뀌었습니다. 다시 읽어 주세요.", "The list has changed. Please refresh.").into()) };
                        if let Err(e) = action.execute() {
                            return Some(if several { format!("{}: {e}", done.name) } else { e });
                        }
                        if let Some(folder) = log::folder() {
                            let size = done.size.or_else(|| sizes.as_ref()?.sizes.get(&done.path).copied());
                            history::add(&folder, history::Done { at: history::now(), size, ..done });
                        }
                        None
                    }).collect();
                    let result = if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) };
                    send(format!("done({})", json(&result.err())));
                });
            }
        })
        .build(&window)?;
    event_loop.run(move |event, _, control_flow| {
        let _ = (&window, &context);
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(script) => {
                let _ = webview.evaluate_script(&script);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *control_flow = ControlFlow::Exit,
            #[cfg(windows)]
            Event::WindowEvent { event: WindowEvent::ThemeChanged(theme), .. } => paint_frame(&window, theme),
            _ => {}
        }
    })
}

/// Paints the title bar and border with --chrome, --ink and --control-line from page.html instead of the Windows accent color.
#[cfg(windows)]
fn paint_frame(window: &tao::window::Window, theme: Theme) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::{Foundation::HWND, Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute}};
    // Colors are in 0xBBGGRR order.
    let (chrome, ink, line): (u32, u32, u32) =
        if theme == Theme::Dark { (0x1c1c1c, 0xf2f2f2, 0x333333) } else { (0xf2f2f2, 0x111111, 0xd4d4d4) };
    for (attribute, color) in [(DWMWA_CAPTION_COLOR, chrome), (DWMWA_TEXT_COLOR, ink), (DWMWA_BORDER_COLOR, line)] {
        // SAFETY: the window is alive and color is valid until the call ends. Windows 10 lacks this attribute, so the call fails and the default color stays.
        let _ = unsafe { DwmSetWindowAttribute(HWND(window.hwnd() as _), attribute, (&raw const color).cast(), 4) };
    }
}

#[cfg(windows)]
fn show_error(message: &str) {
    use windows::{Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW}, core::{HSTRING, w}};
    // SAFETY: both strings live until the call ends.
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("Knoll"), MB_ICONERROR) };
}

#[cfg(not(windows))]
fn show_error(message: &str) {
    eprintln!("{message}");
    // Standard error is not visible when opened from Finder.
    #[cfg(target_os = "macos")]
    let _ = collect::run("/usr/bin/osascript", &["-e", "on run argv", "-e", "display alert \"Knoll\" message (item 1 of argv)", "-e", "end run", message]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_page_has_no_windows_places() {
        let mac = page(true, true);
        assert!(mac.contains("lang=\"en\"") && !mac.contains("Recycle Bin") && !mac.contains(r"%LOCALAPPDATA%\\Knoll\\knoll.log"));
        assert!(mac.contains("~/Library/Application Support/Knoll/knoll.log") && page(false, false) == PAGE);
    }
}
