//! The language of on-screen text. Korean if the system display language is Korean, otherwise English.
use std::sync::OnceLock;

pub fn english() -> bool {
    static ENGLISH: OnceLock<bool> = OnceLock::new();
    // Tests compare the same text on every PC.
    !cfg!(test) && *ENGLISH.get_or_init(|| std::env::var("KNOLL_LANG").map_or_else(|_| !system_is_korean(), |lang| lang != "ko"))
}

#[cfg(windows)]
fn system_is_korean() -> bool {
    // SAFETY: takes no arguments and only returns a value. The low 10 bits are the language, and 0x12 is Korean.
    unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x12 }
}

/// An app opened from Finder has no LANG, so read the language order from the system settings.
#[cfg(target_os = "macos")]
fn system_is_korean() -> bool {
    crate::collect::run("/usr/bin/defaults", &["read", "-g", "AppleLanguages"]).is_ok_and(|list| first_is_korean(&list))
}

/// Printed like `( "ko-KR", "en-US" )`.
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

/// Text with values filled in. Used like format!.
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

    /// The page chooses what to do from text sent by Rust. If only one side is changed, this catches it.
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
            // The first string right after L( is the Korean one.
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
