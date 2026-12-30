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
        // 실행 중에 이름만으로 부르는 DLL도 System32에서만 찾는다.
        // SAFETY: 다른 스레드가 생기기 전에 이 프로세스의 검색 순서만 바꾼다.
        let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
    }
    log::start();
    #[cfg(windows)]
    if env::args().nth(1).as_deref() == Some("--collect") {
        let seconds = env::args().nth(2).and_then(|s| s.parse().ok()).filter(|s| *s > 0).unwrap_or(60);
        return perf::collect(std::time::Duration::from_secs(seconds));
    }
    // 설치 프로그램이 앱을 지우기 전에 부른다.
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

/// 오래 걸리는 일을 따로 돌린다. 도중에 멈춰도 화면이 끝없이 기다리지 않게 알린다.
fn guarded<S: Fn(String) + Send + Sync + 'static>(send: S, work: impl FnOnce(&S) + Send + 'static) {
    thread::spawn(move || {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&send))).is_err() {
            send("crashed()".into());
        }
    });
}

fn json(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).expect("목록은 항상 JSON으로 바꿀 수 있다")
}

/// 화면은 html의 lang을 보고 언어를 고른다. Mac에서는 휴지통의 영어 이름과 기록 파일의 자리가 다르다.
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
        builder.with_window_icon(Icon::from_resource(1, None).ok()) // build.rs가 넣은 아이콘
    };
    let window = builder.build(&event_loop)?;
    #[cfg(windows)]
    paint_frame(&window, window.theme());
    let background = if window.theme() == Theme::Dark { (18, 18, 18, 255) } else { (255, 255, 255, 255) };
    let proxy = event_loop.create_proxy();
    let actions = Arc::new(Mutex::new(HashMap::new()));
    let known: Arc<Mutex<Option<Arc<advice::Known>>>> = Arc::default();
    // 지정하지 않으면 실행 파일 옆에 데이터 폴더가 생긴다.
    let mut context = WebContext::new(log::folder());
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color(background)
        .with_custom_protocol("app".into(), |_, request| {
            let (kind, body): (_, Cow<'static, [u8]>) = match request.uri().path() {
                "/font.woff2" => ("font/woff2", include_bytes!("../assets/PretendardVariable.woff2").as_slice().into()),
                _ => ("text/html; charset=utf-8", page(lang::english(), cfg!(target_os = "macos")).into_bytes().into()),
            };
            Response::builder().header("Content-Type", kind).body(body).expect("고정된 헤더라 실패하지 않는다")
        })
        // 화면은 실행 파일에 든 것만 띄운다. Windows에서는 app:이 http://app.localhost로 바뀐다.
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
                    // 창을 열고 처음 읽을 때만 보여 준다. 다시 읽을 때는 화면에 이미 목록이 있다.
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
                        // 이름이 없으면 기록을 읽어 달라는 뜻이다.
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
                    // 답을 기다리는 동안 새 목록을 넣을 수 있게 잠금은 바로 푼다.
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
                    // 꺼내면서 지워 같은 동작이 두 번 실행되지 않게 한다.
                    let picked: Vec<Option<(actions::Action, history::Done)>> = {
                        let mut actions = actions.lock().unwrap_or_else(|e| e.into_inner());
                        ids.iter().map(|id| actions.remove(id)).collect()
                    };
                    let sizes = known.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let several = picked.len() > 1;
                    let _paused = collect::pause_sizes();
                    // 하나가 실패해도 나머지는 마저 한다.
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

/// 제목 줄과 테두리에 Windows 강조색 대신 page.html의 --chrome, --ink, --control-line을 칠한다.
#[cfg(windows)]
fn paint_frame(window: &tao::window::Window, theme: Theme) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::{Foundation::HWND, Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute}};
    // 색은 0xBBGGRR 순서다.
    let (chrome, ink, line): (u32, u32, u32) =
        if theme == Theme::Dark { (0x1c1c1c, 0xf2f2f2, 0x333333) } else { (0xf2f2f2, 0x111111, 0xd4d4d4) };
    for (attribute, color) in [(DWMWA_CAPTION_COLOR, chrome), (DWMWA_TEXT_COLOR, ink), (DWMWA_BORDER_COLOR, line)] {
        // SAFETY: 창은 살아 있고 color는 호출이 끝날 때까지 유효하다. Windows 10은 이 속성이 없어 실패하며 기본색으로 남는다.
        let _ = unsafe { DwmSetWindowAttribute(HWND(window.hwnd() as _), attribute, (&raw const color).cast(), 4) };
    }
}

#[cfg(windows)]
fn show_error(message: &str) {
    use windows::{Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW}, core::{HSTRING, w}};
    // SAFETY: 두 문자열은 호출이 끝날 때까지 살아 있다.
    unsafe { MessageBoxW(None, &HSTRING::from(message), w!("Knoll"), MB_ICONERROR) };
}

#[cfg(not(windows))]
fn show_error(message: &str) {
    eprintln!("{message}");
    // Finder에서 열면 표준 오류가 보이지 않는다.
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
