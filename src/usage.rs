//! 최근 7일 동안 AI 도구가 실제로 쓴 토큰과, API 정가로 환산한 비용. 각 도구가 이 PC에 남긴 기록에서 숫자만 읽는다.
use crate::lang::tr;
use crate::collect::Item;
use memchr::memmem;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs, thread};

const DAYS: u64 = 7;
const HALF_HOUR: u64 = 1_800_000;

#[derive(Serialize, Default, Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub write: u64,
    pub read: u64,
    pub output: u64,
    pub calls: u64,
    /// API 정가로 환산한 달러
    pub cost: f64,
    /// 가격을 몰라 비용에서 뺀 호출
    pub unpriced: u64,
}

impl Tokens {
    fn add(&mut self, other: Tokens) {
        self.input += other.input;
        self.write += other.write;
        self.read += other.read;
        self.output += other.output;
        self.calls += other.calls;
        self.cost += other.cost;
        self.unpriced += other.unpriced;
    }

    fn total(&self) -> u64 {
        self.input + self.write + self.read + self.output
    }
}

/// 100만 토큰당 달러: 새 입력, 캐시 읽기, 출력.
/// shortcut: 앱에 적어 둔 2026-12-30의 가격, 새 모델이 나오거나 값이 바뀌면 고친다.
/// https://platform.claude.com/docs/en/about-claude/pricing, https://developers.openai.com/api/docs/pricing
fn price(model: &str) -> Option<(f64, f64, f64)> {
    // "claude-haiku-4-5-20251001"의 날짜와 "[1m]"은 가격에 영향이 없다.
    let model = model.split('[').next().unwrap_or(model);
    let model = model.rsplit_once('-').filter(|(_, d)| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())).map_or(model, |(name, _)| name);
    Some(match model {
        "claude-fable-5-2" | "claude-mythos-5-2" => (8.0, 0.2, 40.0),
        "claude-fable-5-1" | "claude-mythos-5-1" => (10.0, 0.25, 50.0),
        "claude-fable-5" | "claude-mythos-5" => (10.0, 1.0, 50.0),
        "claude-opus-5-6" | "claude-opus-5-5" => (4.0, 0.2, 20.0),
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6" | "claude-opus-4-5" => (5.0, 0.5, 25.0),
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => (2.0, 0.1, 10.0),
        "claude-sonnet-5" => (2.0, 0.2, 10.0),
        "claude-sonnet-4-6" | "claude-sonnet-4-5" => (3.0, 0.3, 15.0),
        "claude-haiku-5-5" => (0.1, 0.01, 0.5),
        "claude-haiku-4-5" => (1.0, 0.1, 5.0),
        "gpt-6.3-astra" | "gpt-6.2-astra" => (8.0, 0.4, 40.0),
        "gpt-6-astra" => (10.0, 1.0, 50.0),
        "gpt-6.2-sol" | "gpt-6.1-sol" => (2.0, 0.1, 10.0),
        "gpt-6-sol" => (2.0, 0.2, 10.0),
        "gpt-6.1-terra" => (1.0, 0.05, 5.0),
        "gpt-6-luna" => (0.1, 0.01, 0.5),
        "gpt-5.6-sol" | "gpt-5.5" => (5.0, 0.5, 30.0),
        "gpt-5.6-terra" => (2.0, 0.2, 12.0),
        "gpt-5.6-luna" => (0.2, 0.02, 1.2),
        "gpt-5.4" => (2.5, 0.25, 15.0),
        "gpt-5.4-mini" => (0.75, 0.075, 4.5),
        "gpt-5.3-codex" | "gpt-5.2" => (1.75, 0.175, 14.0),
        "gpt-5.1" => (1.25, 0.125, 10.0),
        _ => return None,
    })
}

/// 호출 하나의 비용을 채운다. 긴 입력은 값이 달라서 여러 호출의 합계로는 계산할 수 없다.
/// `hour`는 캐시 쓰기 가운데 1시간짜리이고, `times`는 빠른 모드처럼 전체에 곱하는 값이다.
fn priced(model: &str, mut tokens: Tokens, hour: u64, times: f64) -> Tokens {
    let Some((input, read, output)) = price(model) else {
        tokens.unpriced = tokens.calls;
        return tokens;
    };
    let prompt = (tokens.input + tokens.write + tokens.read) / tokens.calls.max(1);
    let (long_input, long_output) = match model {
        m if m.starts_with("claude-haiku-5-5") && prompt > 100_000 => (5.0, 5.0),
        m if m.starts_with("gpt-") && prompt > 272_000 => (2.0, 1.5),
        _ => (1.0, 1.0),
    };
    let hour = hour.min(tokens.write);
    let writes = (tokens.write - hour) as f64 * 1.25 + hour as f64 * 2.0;
    let prompt_cost = (tokens.input as f64 + writes) * input + tokens.read as f64 * read;
    tokens.cost = (prompt_cost * long_input + tokens.output as f64 * output * long_output) * times / 1e6;
    tokens
}

struct Call {
    model: String,
    project: String,
    at: u64,
    tokens: Tokens,
}

fn folder(variable: &str, home: &Path, name: &str) -> PathBuf {
    env::var_os(variable).filter(|v| !v.is_empty()).map_or(home.join(name), PathBuf::from)
}

/// 기록을 남기는 도구가 이 PC에 있는지 본다.
pub fn available(home: &Path) -> bool {
    folder("CLAUDE_CONFIG_DIR", home, ".claude").join("projects").is_dir() || folder("CODEX_HOME", home, ".codex").join("sessions").is_dir()
}

pub fn usage() -> Vec<Item> {
    let home = env::home_dir().unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let since = now.saturating_sub(DAYS * 86_400_000);
    let claude = read_all(&folder("CLAUDE_CONFIG_DIR", &home, ".claude").join("projects"), since, claude_file);
    let codex = read_all(&folder("CODEX_HOME", &home, ".codex").join("sessions"), since, codex_file);

    // claude-mem은 자기 호출을 따로 전부 적어 둔다. 대화 기록에는 그 일부만 남으므로 있으면 그 값을 쓴다.
    let is_memory = |c: &Call| c.project.replace('\\', "/").contains("/.claude-mem/");
    let (memory, claude): (Vec<Call>, Vec<Call>) = claude.into_iter().partition(is_memory);
    let memory = claude_mem(&folder("CLAUDE_MEM_DATA_DIR", &home, ".claude-mem").join("claude-mem.db"), since).unwrap_or(memory);

    let mut calls: Vec<Call> = claude.into_iter().chain(codex).collect();
    let mut roots: HashMap<String, String> = HashMap::new();
    for call in &mut calls {
        call.project = roots.entry(call.project.clone()).or_insert_with(|| repository(&call.project)).clone();
    }
    let mut items = group(&calls, tr("모델별", "By model"), |c| (c.model.clone(), String::new()));
    items.extend(group(&memory, tr("플러그인이 뒤에서 쓴 양", "Plugins in the background"), |_| ("claude-mem".into(), String::new())));
    items.extend(group(&calls, tr("프로젝트별", "By project"), |c| {
        let name = Path::new(&c.project).file_name().map_or(tr("알 수 없음", "Unknown").into(), |n| n.to_string_lossy().into_owned());
        (name, c.project.clone())
    }));
    items
}

/// 하위 폴더나 에이전트의 임시 작업 트리에서 연 대화를 그 저장소로 모은다. 저장소가 아니면 그대로 둔다.
fn repository(path: &str) -> String {
    let split = path.replace('\\', "/").find("/.claude/worktrees/").unwrap_or(path.len());
    let path = &path[..split];
    let root = Path::new(path).ancestors().find(|p| p.join(".git").exists());
    root.map_or(path.into(), |p| p.display().to_string())
}

type Name = (String, String);
/// 토큰의 합, 30분마다의 비용, 마지막으로 쓴 때
type Sum = (Tokens, BTreeMap<u64, f64>, u64);

fn group(calls: &[Call], source: &str, key: impl Fn(&Call) -> (String, String)) -> Vec<Item> {
    let mut sums: HashMap<Name, Sum> = HashMap::new();
    for call in calls {
        let (tokens, when, last) = sums.entry(key(call)).or_default();
        tokens.add(call.tokens);
        *when.entry(call.at / HALF_HOUR * HALF_HOUR / 1000).or_default() += call.tokens.cost;
        *last = (*last).max(call.at);
    }
    let mut items: Vec<_> = sums.into_iter().filter(|(_, (tokens, ..))| tokens.total() > 0).collect();
    items.sort_by(|(_, (a, ..)), (_, (b, ..))| b.cost.total_cmp(&a.cost).then(b.total().cmp(&a.total())));
    let item = |((name, path), (tokens, when, last)): (Name, Sum)| Item {
        name,
        path,
        source: source.into(),
        date: last.into(),
        used: Some(tokens),
        when: when.into_iter().collect(),
        ..Default::default()
    };
    items.into_iter().map(item).collect()
}

// ---- 기록 파일

type Calls = HashMap<String, Call>;

/// 기록이 수 GB일 수 있으므로 기간 안에 바뀐 파일만 여러 스레드로 읽는다.
fn read_all(root: &Path, since: u64, read: fn(&Path, u64, &mut Calls)) -> Vec<Call> {
    let mut files = vec![];
    find(root, since, &mut files);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut calls = Calls::new();
        while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            read(file, since, &mut calls);
        }
        calls
    };
    let mut all = Calls::new();
    thread::scope(|s| {
        let workers: Vec<_> = (0..6).map(|_| s.spawn(work)).collect();
        for (id, call) in workers.into_iter().flat_map(|w| w.join().unwrap_or_default()) {
            keep(&mut all, id, call);
        }
    });
    all.into_values().collect()
}

fn find(dir: &Path, since: u64, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        match entry.metadata() {
            Ok(m) if m.is_dir() => find(&path, since, files),
            Ok(m) if m.is_file() && path.extension().is_some_and(|e| e == "jsonl") => {
                let changed = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                if changed.is_some_and(|d| d.as_millis() as u64 >= since) {
                    files.push(path);
                }
            }
            _ => {}
        }
    }
}

/// 한 응답이 여러 줄에 나뉘어 적히고, 이어서 연 대화에는 앞의 기록이 복사된다. 응답마다 가장 나중 값 하나만 센다.
fn keep(calls: &mut Calls, id: String, call: Call) {
    match calls.get(&id) {
        Some(known) if known.tokens.output >= call.tokens.output => {}
        _ => {
            calls.insert(id, call);
        }
    }
}

fn lines(path: &Path, mut each: impl FnMut(&[u8])) {
    let Ok(file) = fs::File::open(path) else { return };
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut line = vec![];
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        each(&line);
        line.clear();
    }
}

#[derive(Deserialize)]
struct ClaudeLine {
    timestamp: Option<String>,
    cwd: Option<String>,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<ClaudeUsage>,
}

#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
struct ClaudeUsage {
    input_tokens: u64,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    output_tokens: u64,
    cache_creation: Option<ClaudeWrites>,
    speed: Option<String>,
    inference_geo: Option<String>,
}

#[derive(Deserialize)]
struct ClaudeWrites {
    #[serde(default)]
    ephemeral_1h_input_tokens: u64,
}

fn claude_file(path: &Path, since: u64, calls: &mut Calls) {
    let usage = memmem::Finder::new("\"output_tokens\"");
    let folder = memmem::Finder::new("\"cwd\"");
    // 작업 중에 폴더를 옮겨 다녀도 대화를 시작한 폴더로 센다.
    let mut project = None;
    lines(path, |line| {
        let counted = usage.find(line).is_some();
        if !counted && (project.is_some() || folder.find(line).is_none()) {
            return;
        }
        let Ok(line) = serde_json::from_slice::<ClaudeLine>(line) else { return };
        if project.is_none() {
            project = line.cwd;
        }
        let Some(ClaudeMessage { id: Some(id), model: Some(model), usage: Some(usage) }) = line.message else { return };
        let at = line.timestamp.as_deref().and_then(epoch).unwrap_or(0);
        if at < since || model.starts_with('<') {
            return;
        }
        let tokens = Tokens {
            input: usage.input_tokens,
            write: usage.cache_creation_input_tokens.unwrap_or(0),
            read: usage.cache_read_input_tokens.unwrap_or(0),
            output: usage.output_tokens,
            calls: 1,
            ..Default::default()
        };
        let hour = usage.cache_creation.map_or(0, |w| w.ephemeral_1h_input_tokens);
        let times = if usage.speed.as_deref() == Some("fast") { 2.0 } else { 1.0 } * if usage.inference_geo.as_deref() == Some("us") { 1.1 } else { 1.0 };
        let tokens = priced(&model, tokens, hour, times);
        keep(calls, id, Call { model, project: project.clone().unwrap_or_default(), at, tokens });
    });
}

fn codex_file(path: &Path, since: u64, calls: &mut Calls) {
    let wanted = ["\"token_count\"", "\"turn_context\"", "\"session_meta\""].map(memmem::Finder::new);
    let (mut project, mut model, mut total) = (String::new(), String::from("Codex"), 0);
    lines(path, |line| {
        if !wanted.iter().any(|w| w.find(line).is_some()) {
            return;
        }
        let Ok(line) = serde_json::from_slice::<serde_json::Value>(line) else { return };
        let payload = &line["payload"];
        if line["type"] == "session_meta" && project.is_empty() {
            project = payload["cwd"].as_str().unwrap_or_default().into();
        } else if line["type"] == "turn_context" {
            model = payload["model"].as_str().unwrap_or(&model).into();
        } else if payload["type"] == "token_count" {
            // 같은 값이 다시 적히기도 하므로 누적값이 늘었을 때만 센다.
            let now = payload["info"]["total_token_usage"]["total_tokens"].as_u64().unwrap_or(0);
            let at = line["timestamp"].as_str().and_then(epoch).unwrap_or(0);
            let count = |key: &str| payload["info"]["last_token_usage"][key].as_u64().unwrap_or(0);
            if now > total && at >= since {
                let (read, write) = (count("cached_input_tokens"), count("cache_write_input_tokens"));
                // Codex의 입력에는 캐시가 들어 있다.
                let input = count("input_tokens").saturating_sub(read + write);
                // shortcut: 빠른 모드로 쓴 것도 표준 가격으로 센다, Codex가 호출마다 속도를 적으면 고친다.
                let tokens = priced(&model, Tokens { input, write, read, output: count("output_tokens"), calls: 1, ..Default::default() }, 0, 1.0);
                let call = Call { model: model.clone(), project: project.clone(), at, tokens };
                calls.insert(format!("{}:{now}", path.display()), call);
            }
            total = now.max(total);
        }
    });
}

/// "2026-12-26T12:42:00.123Z"를 epoch 밀리초로 바꾼다. 두 도구 모두 UTC로 적는다.
fn epoch(text: &str) -> Option<u64> {
    let part = |range: std::ops::Range<usize>| text.get(range)?.parse::<u64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let (hour, minute, second) = (part(11..13)?, part(14..16)?, part(17..19)?);
    // 3월을 한 해의 첫 달로 두면 윤일이 맨 끝에 온다.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year.checked_sub(1)?, month + 9) };
    let days = (365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day).checked_sub(719_469)?;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

// ---- claude-mem

/// 표의 모양이 다른 버전이거나 claude-mem이 없으면 None이다.
fn claude_mem(file: &Path, since: u64) -> Option<Vec<Call>> {
    use rusqlite::{Connection, OpenFlags};
    let database = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    // 캐시 쓰기의 기간을 적지 않던 버전에서는 5분짜리로 센다.
    let select = |hour: &str| {
        database.prepare(&format!(
            "SELECT model, ended_at_epoch, input_tokens, cache_creation_tokens, cache_read_tokens, output_tokens, call_count, {hour}
             FROM observer_model_calls WHERE ended_at_epoch >= ?1"
        ))
    };
    let mut query = select("cache_creation_1h_tokens").or_else(|_| select("0")).ok()?;
    let rows = query.query_map([since as i64], |row| {
        let number = |i| row.get::<_, Option<i64>>(i).map(|n| n.unwrap_or(0).max(0) as u64);
        let model = row.get::<_, Option<String>>(0)?.unwrap_or_default();
        let tokens = Tokens { input: number(2)?, write: number(3)?, read: number(4)?, output: number(5)?, calls: number(6)?, ..Default::default() };
        let tokens = priced(&model, tokens, number(7)?, 1.0);
        Ok(Call { model, project: String::new(), at: number(1)?, tokens })
    });
    rows.ok()?.collect::<Result<_, _>>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_reads_utc_dates() {
        assert_eq!(epoch("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(epoch("2024-02-29T12:00:00Z"), Some(1_709_208_000_000));
        assert_eq!(epoch("2026-12-26T12:42:01.5Z"), Some(1_798_288_921_000));
        assert_eq!(epoch("어제"), None);
    }

    #[test]
    fn repository_joins_subfolders_and_agent_worktrees() {
        let root = env::temp_dir().join(format!("knoll-repository-{}", std::process::id()));
        fs::create_dir_all(root.join("app/.git")).unwrap();
        let app = root.join("app").display().to_string();
        let found = ["src/deep", ".claude/worktrees/agent-1", ""].map(|p| repository(&Path::new(&app).join(p).display().to_string()));
        fs::remove_dir_all(&root).unwrap();
        assert!(found.iter().all(|f| Path::new(f) == Path::new(&app)), "{found:?}");
    }

    #[test]
    fn counts_each_response_once() {
        let root = env::temp_dir().join(format!("knoll-usage-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let claude = |id: &str, cwd: &str, output: u64| {
            format!(r#"{{"cwd":"{cwd}","timestamp":"2026-12-26T00:00:00Z","message":{{"id":"{id}","model":"claude-opus-5-6","usage":{{"input_tokens":1,"cache_read_input_tokens":10,"output_tokens":{output}}}}}}}"#)
        };
        // 나뉘어 적힌 응답, 옮겨 간 폴더, 이어서 연 대화의 복사본
        fs::write(root.join("a.jsonl"), [claude("1", "/w/app", 2), claude("1", "/w/app", 5), claude("2", "/w/app/src", 7)].join("\n")).unwrap();
        fs::write(root.join("b.jsonl"), claude("1", "/w/app", 5)).unwrap();
        let calls = read_all(&root, 0, claude_file);
        let items = group(&calls, "", |c| (c.project.clone(), String::new()));
        assert_eq!(items.len(), 1);
        let used = items[0].used.unwrap();
        assert_eq!((used.input, used.read, used.output, used.calls, used.unpriced), (2, 20, 12, 2, 0));
        // 새 입력 2, 캐시 읽기 20, 출력 12
        let cost = (2.0 * 4.0 + 20.0 * 0.2 + 12.0 * 20.0) / 1e6;
        assert!((used.cost - cost).abs() < 1e-12 && (items[0].when[0].1 - cost).abs() < 1e-12 && items[0].when[0].0 == 1_798_243_200, "{used:?}");

        let codex = |total: u64| {
            format!(r#"{{"type":"event_msg","timestamp":"2026-12-26T00:00:00Z","payload":{{"type":"token_count","info":{{"total_token_usage":{{"total_tokens":{total}}},"last_token_usage":{{"input_tokens":100,"cached_input_tokens":80,"output_tokens":3}}}}}}}}"#)
        };
        fs::write(root.join("a.jsonl"), [codex(103), codex(103), codex(206)].join("\n")).unwrap();
        fs::remove_file(root.join("b.jsonl")).unwrap();
        let mut sum = Tokens::default();
        read_all(&root, 0, codex_file).iter().for_each(|c| sum.add(c.tokens));
        fs::remove_dir_all(&root).unwrap();
        // 모델이 적히지 않은 기록은 가격을 알 수 없다.
        assert_eq!(sum, Tokens { input: 40, read: 160, output: 6, calls: 2, unpriced: 2, ..Default::default() });
    }

    #[test]
    fn prices_each_call() {
        let cost = |model: &str, (input, write, read, output): (u64, u64, u64, u64), hour, times| {
            priced(model, Tokens { input, write, read, output, calls: 1, ..Default::default() }, hour, times).cost
        };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} {b}");
        const M: u64 = 1_000_000;
        // 공식 가격표의 값과 같아야 한다. 캐시 쓰기는 5분이 1.25배, 1시간이 2배이다.
        near(cost("claude-opus-5-6", (M, 0, M, M), 0, 1.0), 4.0 + 0.2 + 20.0);
        near(cost("claude-opus-5-6", (0, M, 0, 0), 0, 1.0), 5.0);
        near(cost("claude-opus-5-6", (0, M, 0, 0), M, 1.0), 8.0);
        near(cost("claude-opus-5-6", (M, 0, 0, M), 0, 2.0), 48.0);
        near(cost("claude-haiku-4-5-20251001", (0, 0, 0, M), 0, 1.0), 5.0);
        near(cost("claude-sonnet-4-6[1m]", (M, 0, 0, 0), 0, 1.0), 3.0);
        // 긴 입력은 그 호출 전체가 비싸진다. 캐시에서 읽은 것도 입력의 길이에 든다.
        near(cost("claude-haiku-5-5", (0, 0, 100_000, M), 0, 1.0), 0.001 + 0.5);
        near(cost("claude-haiku-5-5", (0, 0, 200_000, M), 0, 1.0), 0.01 + 2.5);
        near(cost("gpt-6.2-sol", (0, 0, 272_000, M), 0, 1.0), 0.0272 + 10.0);
        near(cost("gpt-6.2-sol", (0, 0, 300_000, M), 0, 1.0), 0.06 + 15.0);
        let unknown = priced("claude-opus-9", Tokens { output: 5, calls: 1, ..Default::default() }, 0, 1.0);
        assert!(unknown.cost == 0.0 && unknown.unpriced == 1);
    }
}
