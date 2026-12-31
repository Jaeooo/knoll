use crate::lang::tr;
/// Reads the name and description from the front matter of SKILL.md.
/// Many files have ":" in an unquoted description, so a strict YAML parser is not used.
pub fn frontmatter(text: &str) -> (String, String) {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Default::default();
    }
    let block: Vec<&str> = lines.take_while(|l| l.trim_end() != "---").collect();
    (field(&block, "name:"), field(&block, "description:"))
}

fn field(block: &[&str], key: &str) -> String {
    let Some(start) = block.iter().position(|l| l.starts_with(key)) else {
        return String::new();
    };
    let first = block[start][key.len()..].trim();
    let folded = first.starts_with(['>', '|']);
    let rest = block[start + 1..].iter().take_while(|l| l.trim().is_empty() || l.starts_with([' ', '\t']));
    let words: Vec<&str> = (if folded { "" } else { first })
        .split_whitespace()
        .chain(rest.flat_map(|l| l.split_whitespace()))
        .collect();
    let value = words.join(" ");
    if folded {
        value
    } else if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        inner.replace("''", "'")
    } else if value.starts_with('"') {
        serde_json::from_str(&value).unwrap_or_else(|_| value.trim_matches('"').to_string())
    } else {
        value
    }
}

/// Keeps only "host/owner/repository" of a remote address. Drops tokens and queries in it.
pub fn remote_label(config: &str) -> String {
    let url = config
        .lines()
        .map(str::trim)
        .skip_while(|l| *l != "[remote \"origin\"]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| l.strip_prefix("url")?.trim_start().strip_prefix('='))
        .map(str::trim);
    let Some(url) = url else { return String::new() };
    let address = url.split(['?', '#']).next().unwrap_or_default();
    let parts = match address.split_once("://") {
        Some(("http" | "https" | "ssh" | "git", rest)) => rest.split_once('/'),
        Some(_) => None,
        None => address.split_once(':').filter(|(host, _)| host.len() > 1 && !host.contains(['/', '\\'])),
    };
    match parts {
        Some((host, path)) => {
            let host = host.rsplit('@').next().unwrap_or_default();
            let path = path.trim_end_matches('/');
            format!("{host}/{}", path.strip_suffix(".git").unwrap_or(path))
        }
        None => tr("로컬 원격 저장소", "Local remote").into(),
    }
}

/// Install dates in the registry should be YYYYMMDD, but some apps write other values, so use only valid dates.
#[cfg(any(test, windows))]
pub fn install_date(value: &str) -> String {
    if value.len() != 8 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return String::new();
    }
    let (year, month, day) = (&value[..4], &value[4..6], &value[6..]);
    if ("01"..="12").contains(&month) && ("01"..="31").contains(&day) {
        format!("{year}-{month}-{day}")
    } else {
        String::new()
    }
}

/// Reads both values from "name version" lines. Skips indented lines and lines that start with "- ".
pub fn name_version(line: &str) -> Option<(String, String)> {
    if line.starts_with([' ', '\t', '-']) {
        return None;
    }
    let (name, version) = line.trim().split_once([' ', '|'])?;
    let version = version.trim_end_matches(':');
    let number = version.strip_prefix('v').unwrap_or(version);
    number.starts_with(|c: char| c.is_ascii_digit()).then(|| (name.into(), number.into()))
}

/// The first version number in command output or a settings line
pub fn version_in(text: &str) -> Option<String> {
    let words = text.split(|c: char| c.is_whitespace() || c == '=' || c == '"');
    let mut numbers = words.map(|w| w.trim_start_matches("go").trim_start_matches('v'));
    numbers.find(|w| w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.')).map(String::from)
}

/// Reads (tokens used per session, hooks) from `claude plugin details` output. Empty if the format changes.
pub fn plugin_details(output: &str) -> (String, String) {
    let line = |start: &str| output.lines().map(str::trim).find_map(|l| l.strip_prefix(start)).unwrap_or_default().trim();
    let tokens = line("Always-on:").split(" tok").next().unwrap_or_default().trim_start_matches('~');
    let hooks = line("Hooks (").split_once(')').map_or("", |(_, names)| names.trim());
    (tokens.into(), hooks.split("  ").next().unwrap_or_default().into())
}

/// Removes the version at the end of "name 1.2.3".
pub fn without_version(name: &str) -> &str {
    let Some((start, last)) = name.trim_end().rsplit_once(char::is_whitespace) else { return name };
    let number = last.strip_prefix('v').unwrap_or(last);
    let version = number.starts_with(|c: char| c.is_ascii_digit()) && number.chars().all(|c| c.is_ascii_digit() || c == '.');
    if version { start.trim_end() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_description_style() {
        let read = |d: &str| frontmatter(&format!("---\nname: a\ndescription: {d}\nother: x\n---\n본문")).1;
        assert_eq!(read(">\n  첫 줄\n  둘째 줄"), "첫 줄 둘째 줄");
        assert_eq!(read(">-\r\n  첫 줄\r\n\r\n  둘째 줄\r"), "첫 줄 둘째 줄");
        assert_eq!(read(r#""따옴표: \"있음\"""#), "따옴표: \"있음\"");
        assert_eq!(read("'it''s'"), "it's");
        assert_eq!(read("Use this. Triggers include: x"), "Use this. Triggers include: x");
        assert_eq!(frontmatter("본문만 있음"), Default::default());
    }

    #[test]
    fn drops_credentials_from_remotes() {
        let label = |url: &str| remote_label(&format!("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = {url}\n\tfetch = x\n"));
        assert_eq!(label("https://user:SECRET@github.com/me/repo.git"), "github.com/me/repo");
        assert_eq!(label("https://github.com/me/repo?token=SECRET"), "github.com/me/repo");
        assert_eq!(label("git@github.com:me/repo.git"), "github.com/me/repo");
        assert_eq!(label("C:/repos/local"), "로컬 원격 저장소");
        assert_eq!(remote_label(""), "");
    }

    #[test]
    fn reads_versions_and_plugin_details() {
        let read = |t| version_in(t).unwrap_or_default();
        assert_eq!([read("v24.22.2\n"), read("go version go1.25.1 windows/amd64"), read("version = 3.12.4"), read("없음")], ["24.22.2", "1.25.1", "3.12.4", ""]);
        let output = "  Skills (6)  a, b\n  Hooks (2)  Stop, Setup  (harness-only)\n\n  Always-on:   ~1.2k tok   added";
        assert_eq!(plugin_details(output), ("1.2k".into(), "Stop, Setup".into()));
        assert_eq!(plugin_details("Hooks (0)\n"), Default::default());
    }

    #[test]
    fn blanks_invalid_install_dates() {
        assert_eq!(["20261113", "20264707", "1797520520", ""].map(install_date), ["2026-11-13", "", "", ""]);
    }

    #[test]
    fn reads_package_lines() {
        let read = |l| name_version(l).map(|(n, v)| format!("{n}@{v}"));
        assert_eq!(read("paper-search-mcp v0.1.4").as_deref(), Some("paper-search-mcp@0.1.4"));
        assert_eq!(read("ripgrep v14.1.0:").as_deref(), Some("ripgrep@14.1.0"));
        assert_eq!(read("git|2.50.0").as_deref(), Some("git@2.50.0"));
        assert_eq!(read("- paper-search"), None);
        assert_eq!(read("    rg.exe"), None);
    }

    #[test]
    fn versions_leave_the_name() {
        assert_eq!((without_version("node.js 24.1"), without_version("7-zip 24 beta"), without_version("app v2")), ("node.js", "7-zip 24 beta", "app"));
    }
}
