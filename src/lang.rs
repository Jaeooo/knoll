//! 화면에 나오는 글의 언어. 시스템의 표시 언어가 한국어이면 한국어, 아니면 영어이다.
use std::sync::OnceLock;

pub fn english() -> bool {
    static ENGLISH: OnceLock<bool> = OnceLock::new();
    // 시험은 어느 PC에서나 같은 글을 비교한다.
    !cfg!(test) && *ENGLISH.get_or_init(|| std::env::var("KNOLL_LANG").map_or_else(|_| !system_is_korean(), |lang| lang != "ko"))
}

#[cfg(windows)]
fn system_is_korean() -> bool {
    // SAFETY: 인수가 없고 값만 돌려준다. 아래 10비트가 언어이고 0x12가 한국어이다.
    unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x12 }
}

/// Finder에서 연 앱에는 LANG이 없으므로 시스템 설정의 언어 순서를 읽는다.
#[cfg(target_os = "macos")]
fn system_is_korean() -> bool {
    crate::collect::run("/usr/bin/defaults", &["read", "-g", "AppleLanguages"]).is_ok_and(|list| first_is_korean(&list))
}

/// `( "ko-KR", "en-US" )`처럼 나온다.
#[cfg(any(test, target_os = "macos"))]
fn first_is_korean(list: &str) -> bool {
    list.trim_start_matches(|c: char| !c.is_ascii_alphabetic()).starts_with("ko")
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_is_korean() -> bool {
    std::env::var("LANG").is_ok_and(|l| l.starts_with("ko"))
}

pub fn tr(korean: &'static str, english: &'static str) -> &'static str {
    if self::english() { english } else { korean }
}

/// 값을 끼워 넣는 글. format!처럼 쓴다.
macro_rules! trf {
    ($korean:literal, $english:literal $(, $value:expr)* $(,)?) => {
        if $crate::lang::english() { format!($english $(, $value)*) } else { format!($korean $(, $value)*) }
    };
}
pub(crate) use trf;

#[cfg(test)]
mod tests {
    #[test]
    fn mac_language_is_the_first_one() {
        assert!(super::first_is_korean("(\n    \"ko-KR\",\n    \"en-US\"\n)"));
        assert!(!super::first_is_korean("(\n    \"en-US\",\n    \"ko-KR\"\n)") && !super::first_is_korean(""));
    }

    const PAGE: &str = include_str!("page.html");

    /// 화면은 Rust가 보낸 글을 보고 동작을 고른다. 한쪽만 고치면 여기서 걸린다.
    #[test]
    fn page_and_rust_share_the_compared_text() {
        let rust = [include_str!("collect.rs"), include_str!("system.rs"), include_str!("usage.rs"), include_str!("perf/store.rs")].concat();
        for (korean, english) in [
            ("제거", "Remove"),
            ("켜기", "Turn on"),
            ("끄기", "Turn off"),
            ("서비스", "Service"),
            ("캐시", "Cache"),
            ("플러그인이 뒤에서 쓴 양", "Plugins in the background"),
            ("프로젝트별", "By project"),
            ("분", "min"),
            ("번", "times"),
        ] {
            assert!(PAGE.contains(&format!("L('{korean}', '{english}')")), "page.html: {korean}");
            assert!(rust.contains(&format!("\"{korean}\", \"{english}\"")), "Rust: {korean}");
        }
        assert!(PAGE.contains("L('플러그인 ', 'Plugin ')") && rust.contains(r#""플러그인 {}", "Plugin {}""#));
    }

    #[test]
    fn page_has_english_for_every_korean_text() {
        let korean = |s: &str| s.chars().any(|c| ('가'..='힣').contains(&c));
        for (number, line) in PAGE.lines().enumerate() {
            let code = line.split(" // ").next().unwrap_or_default().trim_start();
            if code.starts_with("//") || code.starts_with("/*") || code.contains("data-en") {
                continue;
            }
            // L( 바로 뒤의 첫 문자열이 한국어 자리이다.
            let mut pieces = code.split("L(");
            let outside = pieces.next().is_some_and(korean)
                || pieces.any(|p| {
                    let quote = p.chars().next().unwrap_or(' ');
                    korean(p.get(1..).and_then(|rest| rest.split_once(quote)).map_or(p, |(_, after)| after))
                });
            assert!(!outside, "page.html {}: {code}", number + 1);
        }
    }
}
