//! The SQLite file that holds performance records. 1-minute values only feed the summaries and are kept for 7 days; hourly and daily summaries, test results and events are kept for good.
use crate::lang::{tr, trf};
use super::bench::{self, Score};
use super::moment::{self, AROUND};
use super::judge::{Rule, Verdict, judge, percentile};
use super::sample::{CLOCK, COLUMNS, CPU, Process, Sample};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, Result, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct Store(Connection);

/// Metric, verdict, (day number, value)
type Judged = (&'static Metric, Verdict, Vec<(i64, f64)>);

const KEEP_SAMPLES: i64 = 7 * 86_400;
/// Interval (seconds) for keeping records older than 7 days. If one day is chosen, only the last 7 days have hourly summaries, and only daily ones remain after that.
pub const STEPS: [i64; 3] = [600, 3600, DAILY];
const DAILY: i64 = 86_400;
/// The longest time (seconds) of 1-minute values kept for one moment, and how many are kept per day. Keeps the size from growing while a problem goes on.
const LONGEST: i64 = 7200;
const MOST_A_DAY: i64 = 10;

/// Columns where lower is worse. worst in the hourly summary holds their low 5% point; for the others it is the high 5% point.
const LOW_IS_WORSE: [&str; 4] = ["clock", "limit_pct", "free_mb", "disk_free_mb"];
/// Clock while CPU use is above 70%. This name exists only in the hourly summary.
const BUSY_CLOCK: &str = "clock_busy";

/// Metrics that can be viewed in finer steps than a day: the on-screen metric, the expression that groups 10 minutes, and the name and column in the hourly summary
const FINE: [(&str, &str, &str, &str); 7] = [
    ("clock", "avg(CASE WHEN cpu>=70 THEN clock END)", BUSY_CLOCK, "mean"),
    ("gpu_temp", "max(gpu_temp)", "gpu_temp", "high"),
    ("disk_ms", "avg(disk_ms)", "disk_ms", "mean"),
    ("commit_pct", "avg(commit_pct)", "commit_pct", "mean"),
    ("free_mb", "min(free_mb)", "free_mb", "low"),
    ("cpu", "avg(cpu)", "cpu", "mean"),
    ("disk_free_mb", "min(disk_free_mb)", "disk_free_mb", "low"),
];

pub struct Metric {
    pub id: &'static str,
    /// Korean and English
    pub label: [&'static str; 2],
    unit: [&'static str; 2],
    rule: Rule,
    /// What it means and how to read it
    about: [&'static str; 2],
}

pub fn pick([korean, english]: [&'static str; 2]) -> &'static str {
    tr(korean, english)
}

/// Startup state is stored as on and off, so that the value stays the same when the language changes.
fn shown(value: &str) -> &str {
    match value {
        "on" => tr("켜짐", "on"),
        "off" => tr("꺼짐", "off"),
        other => other,
    }
}

const fn metric(id: &'static str, label: [&'static str; 2], unit: [&'static str; 2], rule: Rule, about: [&'static str; 2]) -> Metric {
    Metric { id, label, unit, rule, about }
}

/// The order on screen. 20% and 10% are starting values. Tests that always do the same work vary little, so they use 10%.
pub const METRICS: [Metric; 20] = [
    metric(
        "bench_single",
        ["코어 하나 속도", "Single-core speed"],
        ["점", ""],
        Rule::Lower(0.1),
        ["5초 동안 코어 하나로 같은 계산을 시킨 결과입니다. 높을수록 빠릅니다.", "Result of the same calculation on one core for 5 seconds. Higher is faster."],
    ),
    metric(
        "bench_all",
        ["전체 코어 속도", "All-core speed"],
        ["점", ""],
        Rule::Lower(0.1),
        ["모든 코어로 같은 계산을 2분 동안 시켰을 때 처음 10초의 속도입니다. 높을수록 빠릅니다.", "Speed over the first 10 seconds of a 2-minute calculation on every core. Higher is faster."],
    ),
    metric(
        "bench_keep",
        ["2분 뒤 유지율", "Speed kept after 2 min"],
        ["%", "%"],
        Rule::Lower(0.1),
        ["2분 계산의 마지막 10초를 처음 10초와 비교한 값입니다. 처음 속도는 그대로인데 이 값만 떨어지면 냉각 문제일 수 있습니다.", "The last 10 seconds of the 2-minute calculation compared with the first 10. If only this drops, cooling may be the problem."],
    ),
    metric(
        "read_ms",
        ["디스크 읽기 시간", "Disk read time"],
        ["ms", "ms"],
        Rule::Higher(0.2),
        ["작은 조각을 무작위로 읽을 때 한 번에 걸린 시간입니다. 낮을수록 빠릅니다.", "Time for one small random read. Lower is faster."],
    ),
    metric(
        "write_mbps",
        ["디스크 쓰기 속도", "Disk write speed"],
        ["MB/s", "MB/s"],
        Rule::Lower(0.2),
        ["128MB를 차례로 쓴 속도입니다. 높을수록 빠릅니다.", "Speed of writing 128 MB in order. Higher is faster."],
    ),
    metric(
        "boot_s",
        ["부팅 시간", "Boot time"],
        ["초", " s"],
        Rule::Higher(0.2),
        ["Windows가 기록한 부팅 시간입니다. 관리자 권한으로 읽는 기록을 켜야 나옵니다.", "Boot time recorded by Windows. Needs the administrator records to be turned on."],
    ),
    metric(
        "crashes",
        ["앱 충돌과 멈춤", "App crashes and hangs"],
        ["번", "times"],
        Rule::Count,
        ["Windows가 기록한 앱의 충돌과 응답 없음의 수입니다. 최근 7일의 합을 평소 한 주와 비교합니다.", "Crashes and hangs recorded by Windows. The last 7 days are compared with a usual week."],
    ),
    metric(
        "faults",
        ["시스템 오류", "System errors"],
        ["번", "times"],
        Rule::Count,
        ["비정상 종료, 블루스크린, 하드웨어와 디스크 오류, 그래픽 드라이버 재시작의 수입니다.", "Unexpected shutdowns, blue screens, hardware and disk errors, and graphics driver restarts."],
    ),
    metric(
        "stability",
        ["Windows 안정성 점수", "Windows stability score"],
        ["점", ""],
        Rule::Lower(0.2),
        ["Windows가 오류와 설치 기록으로 매기는 1~10점의 점수입니다. 하루의 마지막 값입니다.", "A score from 1 to 10 that Windows gives based on errors and installs. This is the last value of each day."],
    ),
    metric(
        "clock",
        ["부하 중 CPU 클럭", "CPU clock under load"],
        ["%", "%"],
        Rule::Lower(0.1),
        ["CPU를 70% 넘게 쓴 때의 평균 클럭입니다. 기본 클럭이 100%입니다. 발열이나 전원 제한이 있으면 떨어집니다.", "Average clock while the CPU is over 70% busy. The base clock is 100%. Heat or power limits lower it."],
    ),
    metric(
        "limited",
        ["CPU 성능 제한", "CPU speed limited"],
        ["분", "min"],
        Rule::Higher(0.2),
        ["펌웨어나 전원 설정이 CPU 속도를 제한한 시간입니다.", "Time during which firmware or power settings limited the CPU."],
    ),
    metric(
        "gpu_temp",
        ["GPU 최고 온도", "Highest GPU temperature"],
        ["°C", "°C"],
        Rule::Above(10.0),
        ["그날 가장 높았던 온도입니다. 게임처럼 부하가 큰 일을 한 날에는 높아집니다.", "The highest temperature of the day. It rises on days with heavy work such as games."],
    ),
    metric(
        "ssd_temp",
        ["SSD 최고 온도", "Highest SSD temperature"],
        ["°C", "°C"],
        Rule::Above(10.0),
        ["한 시간마다 읽은 값 가운데 그날 가장 높았던 온도입니다.", "The highest of the hourly readings that day."],
    ),
    metric(
        "ssd_wear",
        ["SSD 수명 사용", "SSD life used"],
        ["%", "%"],
        Rule::Show,
        ["제조사가 보장한 쓰기 수명 가운데 쓴 비율입니다.", "Share of the write endurance rated by the manufacturer that has been used."],
    ),
    metric(
        "disk_ms",
        ["디스크 응답 시간", "Disk response time"],
        ["ms", "ms"],
        Rule::Higher(0.2),
        ["평소 쓰는 동안 디스크 요청 하나에 걸린 시간입니다. 하루 가운데 느린 쪽 5% 지점의 값입니다.", "Time per disk request during normal use. This is the slowest 5% point of the day."],
    ),
    metric(
        "commit_pct",
        ["메모리 약속량", "Committed memory"],
        ["%", "%"],
        Rule::Higher(0.2),
        ["프로그램에 내주기로 한 메모리가 한도에서 차지하는 비율입니다. 하루 가운데 높은 쪽 5% 지점의 값입니다.", "Memory promised to programs as a share of the limit. This is the highest 5% point of the day."],
    ),
    metric(
        "free_mb",
        ["여유 메모리", "Free memory"],
        ["GB", "GB"],
        Rule::Show,
        ["하루 가운데 적은 쪽 5% 지점의 값입니다.", "The lowest 5% point of the day."],
    ),
    metric(
        "cpu",
        ["CPU 사용률", "CPU usage"],
        ["%", "%"],
        Rule::Show,
        ["켜져 있던 시간의 평균입니다. 많이 썼다고 느려진 것은 아니어서 판정하지 않습니다.", "Average while the PC was on. Heavy use is not a slowdown, so this is not judged."],
    ),
    metric(
        "disk_free_mb",
        ["남은 디스크 공간", "Free disk space"],
        ["GB", "GB"],
        Rule::Show,
        ["Windows가 든 드라이브에서 그날 가장 적었던 값입니다.", "The lowest value of the day on the Windows drive."],
    ),
    metric(
        "on_min",
        ["켜져 있던 시간", "Time on"],
        ["분", "min"],
        Rule::Show,
        ["수집기가 값을 읽은 시간입니다.", "Time during which the collector took readings."],
    ),
];

const CRASHES: &str = "'crash','hang'";
const FAULTS: &str = "'shutdown','bluescreen','hardware','graphics','disk'";
/// Events that could explain a change in performance
const CHANGES: &str = "'update','driver','app','startup','folder','windows','power'";

pub fn folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Knoll"))
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[derive(Serialize)]
struct Shown<'a> {
    id: &'a str,
    label: &'a str,
    unit: &'a str,
    about: &'a str,
    #[serde(flatten)]
    verdict: Verdict,
    /// What changed from three days before the day it got worse up to that day
    near: Vec<Value>,
    days: Vec<(i64, f64)>,
    /// 10-minute values of the last 24 hours
    hours: Vec<(i64, f64)>,
    /// Hourly values of the last 7 days
    week: Vec<(i64, f64)>,
    /// Whether a date can be picked to see hourly values
    fine: bool,
}

/// The shape of the file left by the administrator task
#[derive(Deserialize)]
struct Hardware {
    at: i64,
    disks: Vec<HardwareDisk>,
    boots: Vec<(i64, f64)>,
}

#[derive(Deserialize)]
struct HardwareDisk {
    temp: Option<f64>,
    wear: Option<f64>,
}

fn meta(db: &Connection, key: &str) -> Option<i64> {
    db.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0)).optional().ok().flatten()
}

/// The worst 1% point of a usual day. It is a median over the last 30 days, so one odd day does not move it. Missing until seven days are collected.
fn usual_edges(db: &Connection, today: i64) -> Result<[Option<f64>; moment::WATCHED.len()]> {
    let mut found = [None; moment::WATCHED.len()];
    let mut query = db.prepare("SELECT value FROM days WHERE metric=?1 AND day>?2")?;
    for (usual, id) in found.iter_mut().zip(moment::WATCHED) {
        let days: Vec<f64> = query.query_map(params![format!("edge:{id}"), today - 30], |r| r.get(0))?.collect::<Result<_>>()?;
        *usual = percentile(&days, 0.5).filter(|_| days.len() >= moment::LEARN);
    }
    Ok(found)
}

/// Looks for moments in 1-minute values not checked yet. One that has not ended is looked at again from its start next time.
fn find_moments(db: &Connection, today: i64) -> Result<()> {
    let usual = usual_edges(db, today)?;
    if usual.iter().all(Option::is_none) {
        return Ok(());
    }
    let from = meta(db, "scanned").unwrap_or(0);
    let mut query = db.prepare("SELECT * FROM samples WHERE at>=?1 ORDER BY at")?;
    let mut samples: Vec<(i64, Sample)> = vec![];
    let mut rows = query.query([from])?;
    while let Some(row) = rows.next()? {
        let mut sample = Sample::default();
        for (n, value) in sample.iter_mut().enumerate() {
            *value = row.get(n + 1)?;
        }
        samples.push((row.get(0)?, sample));
    }
    let Some(end) = samples.last().map(|s| s.0) else { return Ok(()) };
    let found = moment::find(&samples, &usual);
    db.execute("DELETE FROM moments WHERE at>=?1 AND kind!=?2", params![from, moment::MARKED])?;
    for m in &found {
        db.execute("INSERT OR REPLACE INTO moments VALUES(?1,?2,?3,?4,?5)", params![m.at, m.kind, m.until, m.value, m.usual])?;
    }
    db.execute(
        "DELETE FROM moments WHERE (at, kind) IN (SELECT at, kind FROM
           (SELECT at, kind, row_number() OVER (PARTITION BY date(at,'unixepoch','localtime') ORDER BY at) AS n FROM moments WHERE kind!=?1) WHERE n>?2)",
        params![moment::MARKED, MOST_A_DAY],
    )?;
    let next = found.last().filter(|m| end - m.until <= AROUND).map_or(end - 180, |m| m.at);
    db.execute("INSERT OR REPLACE INTO meta VALUES('scanned',?1)", [next.max(from)])?;
    Ok(())
}

fn add_hour(db: &Connection, at: i64, name: &str, values: &[f64]) -> Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let at_worst = if LOW_IS_WORSE.contains(&name) || name == BUSY_CLOCK { 0.05 } else { 0.95 };
    db.execute(
        "INSERT OR REPLACE INTO hours VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![at, name, values.len() as i64, values.iter().sum::<f64>() / values.len() as f64, percentile(values, 0.0), percentile(values, 1.0), percentile(values, at_worst)],
    )?;
    Ok(())
}

impl Store {
    pub fn open(folder: &Path) -> Result<Self> {
        let _ = std::fs::create_dir_all(folder);
        let db = Connection::open(folder.join("perf.db"))?;
        // The window and the collector can use it together.
        db.busy_timeout(Duration::from_secs(10))?;
        let columns = COLUMNS.map(|c| format!("{c} REAL")).join(",");
        // journal_mode returns the new value, so call it with execute_batch. Day numbers are Julian days of local dates.
        db.execute_batch(&format!(
            "PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS samples(at INTEGER PRIMARY KEY, {columns});
             CREATE TABLE IF NOT EXISTS names(id INTEGER PRIMARY KEY, name TEXT UNIQUE);
             CREATE TABLE IF NOT EXISTS processes(at INTEGER, name INTEGER, cpu INTEGER, memory INTEGER, io INTEGER, PRIMARY KEY(at, name)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS days(day INTEGER, metric TEXT, value REAL, PRIMARY KEY(day, metric)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS day_processes(day INTEGER, name INTEGER, cpu REAL, memory REAL, PRIMARY KEY(day, name)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS hours(at INTEGER, metric TEXT, minutes INTEGER, mean REAL, low REAL, high REAL, worst REAL, PRIMARY KEY(at, metric)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS hour_processes(at INTEGER, name INTEGER, cpu INTEGER, memory INTEGER, io INTEGER, PRIMARY KEY(at, name)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS moments(at INTEGER, kind TEXT, until INTEGER, value REAL, usual REAL, PRIMARY KEY(at, kind)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS benches(at INTEGER PRIMARY KEY, version INTEGER, load REAL, single REAL, first REAL, last REAL,
               clock_first REAL, clock_last REAL, write_mbps REAL, read_ms REAL);
             CREATE TABLE IF NOT EXISTS events(at INTEGER, kind TEXT, name TEXT, detail TEXT, PRIMARY KEY(at, kind, name)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS snapshots(kind TEXT, name TEXT, value TEXT, PRIMARY KEY(kind, name)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value) WITHOUT ROWID;"
        ))?;
        Ok(Self(db))
    }

    pub fn meta(&self, key: &str) -> Option<i64> {
        meta(&self.0, key)
    }

    pub fn set_meta(&self, key: &str, value: Option<i64>) -> Result<usize> {
        match value {
            Some(value) => self.0.execute("INSERT OR REPLACE INTO meta VALUES(?1,?2)", params![key, value]),
            None => self.0.execute("DELETE FROM meta WHERE key=?1", [key]),
        }
    }

    pub fn add_sample(&mut self, at: i64, sample: &Sample, processes: &[(String, Process)]) -> Result<()> {
        let tx = self.0.transaction()?;
        let marks = vec!["?"; COLUMNS.len()].join(",");
        tx.execute(&format!("INSERT OR REPLACE INTO samples VALUES({at},{marks})"), params_from_iter(sample))?;
        for (name, p) in processes {
            tx.execute("INSERT OR IGNORE INTO names(name) VALUES(?1)", [name])?;
            tx.execute(
                "INSERT OR REPLACE INTO processes SELECT ?1, id, ?3, ?4, ?5 FROM names WHERE name=?2",
                params![at, name, (p.cpu * 10.0).round() as i64, p.memory_mb.round() as i64, p.io_kb.round() as i64],
            )?;
        }
        tx.commit()
    }

    /// Average CPU use over the last `minutes` minutes
    pub fn recent_cpu(&self, minutes: i64) -> Option<f64> {
        self.0.query_row("SELECT avg(cpu) FROM samples WHERE at>?1", [now() - minutes * 60], |r| r.get(0)).ok().flatten()
    }

    /// `load` is the CPU use right before the test. At 25% or more, other programs may have slowed it down, so it is not used for judging.
    pub fn add_bench(&self, load: f64, s: &Score) -> Result<()> {
        let disk = s.disk.as_ref();
        self.0.execute(
            "INSERT OR REPLACE INTO benches VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![now(), bench::VERSION, load, s.single, s.first, s.last, s.clock_first, s.clock_last, disk.map(|d| d.write_mbps), disk.map(|d| d.read_ms)],
        )?;
        Ok(())
    }

    pub fn benched_today(&self) -> bool {
        let quiet = "SELECT count(*) FROM benches WHERE load<25 AND date(at,'unixepoch','localtime')=date('now','localtime')";
        self.0.query_row(quiet, [], |r| r.get::<_, i64>(0)).is_ok_and(|n| n > 0)
    }

    pub fn add_event(&self, at: i64, kind: &str, name: &str, detail: &str) -> Result<usize> {
        self.0.execute("INSERT OR IGNORE INTO events VALUES(?1,?2,?3,?4)", params![at, kind, name, detail])
    }

    /// Compares with what was seen last time and records changes as events. A kind seen for the first time is stored only as a baseline.
    /// A failed read would look as if everything was deleted, so an empty list is ignored.
    pub fn snapshot(&mut self, kind: &str, found: &BTreeMap<String, String>) -> Result<()> {
        if found.is_empty() {
            return Ok(());
        }
        let known: BTreeMap<String, String> = {
            let mut query = self.0.prepare("SELECT name, value FROM snapshots WHERE kind=?1")?;
            query.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_>>()?
        };
        let tx = self.0.transaction()?;
        let at = now();
        if !known.is_empty() {
            let event = |name: &str, detail: String| tx.execute("INSERT OR IGNORE INTO events VALUES(?1,?2,?3,?4)", params![at, kind, name, detail]);
            for (name, value) in found {
                match known.get(name) {
                    Some(old) if old == value => {}
                    Some(old) => drop(event(name, trf!("{}에서 {}", "{} to {}", shown(old), shown(value)))?),
                    None => drop(event(name, trf!("추가 {}", "Added {}", shown(value)).trim().into())?),
                }
            }
            for name in known.keys().filter(|n| !found.contains_key(*n)) {
                event(name, tr("삭제", "Removed").into())?;
            }
        }
        tx.execute("DELETE FROM snapshots WHERE kind=?1", [kind])?;
        for (name, value) in found {
            tx.execute("INSERT INTO snapshots VALUES(?1,?2,?3)", params![kind, name, value])?;
        }
        tx.commit()
    }

    /// Folder sizes always drift a little, so record one only when it differs from the last record by more than 1GB.
    pub fn folder_size(&self, name: &str, bytes: u64) -> Result<()> {
        const GB: f64 = 1_073_741_824.0;
        let known: Option<String> = self.0.query_row("SELECT value FROM snapshots WHERE kind='folder' AND name=?1", [name], |r| r.get(0)).optional()?;
        let old = known.and_then(|v| v.parse::<f64>().ok());
        let change = (bytes as f64 - old.unwrap_or(bytes as f64)) / GB;
        if change.abs() >= 1.0 {
            self.add_event(now(), "folder", name, &format!("{change:+.1}GB"))?;
        }
        if old.is_none() || change.abs() >= 1.0 {
            self.0.execute("INSERT OR REPLACE INTO snapshots VALUES('folder',?1,?2)", params![name, bytes.to_string()])?;
        }
        Ok(())
    }

    pub fn add_stability(&self, at: i64, value: f64) -> Result<usize> {
        self.0.execute("INSERT OR REPLACE INTO days VALUES(julianday(date(?1,'unixepoch','localtime'))+0.5,'stability',?2)", params![at, value])
    }

    /// Reads the file left by the administrator task. It is in a folder that normal rights cannot change.
    pub fn read_hardware(&self, file: &Path) -> Result<()> {
        let Some(found) = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<Hardware>(&b).ok()) else { return Ok(()) };
        if self.meta("hardware") == Some(found.at) {
            return Ok(());
        }
        let highest = |value: fn(&HardwareDisk) -> Option<f64>| found.disks.iter().filter_map(value).reduce(f64::max);
        // A disk that does not report temperature returns 0.
        for (metric, value) in [("ssd_temp", highest(|d| d.temp).filter(|t| *t > 0.0)), ("ssd_wear", highest(|d| d.wear))] {
            let Some(value) = value else { continue };
            self.0.execute(
                "INSERT INTO days VALUES(julianday(date(?1,'unixepoch','localtime'))+0.5,?2,?3) ON CONFLICT DO UPDATE SET value=max(value,excluded.value)",
                params![found.at, metric, value],
            )?;
        }
        for (at, seconds) in &found.boots {
            self.add_event(*at, "boot", "", &format!("{seconds:.1}"))?;
        }
        self.set_meta("hardware", Some(found.at))?;
        Ok(())
    }

    /// Reduces 1-minute values and events to hourly and daily values and deletes old 1-minute values. Repeated calls give the same result.
    pub fn summarize(&mut self) -> Result<()> {
        let today = self.today()?;
        let from = self.meta("summarized").unwrap_or(0);
        let kept = self.step();
        let step = kept.min(3600);
        // If writing starts after a read, it fails instead of waiting when the other side wrote in between.
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut days: BTreeMap<i64, Vec<Sample>> = BTreeMap::new();
        let mut hours: BTreeMap<i64, Vec<Sample>> = BTreeMap::new();
        {
            let mut query = tx.prepare("SELECT cast(julianday(date(at,'unixepoch','localtime'))+0.5 AS INTEGER) AS day, * FROM samples WHERE day>=?1")?;
            let mut rows = query.query([from])?;
            while let Some(row) = rows.next()? {
                let mut sample = Sample::default();
                for (n, value) in sample.iter_mut().enumerate() {
                    *value = row.get(n + 2)?;
                }
                hours.entry(row.get::<_, i64>(1)? / step * step).or_default().push(sample);
                days.entry(row.get(0)?).or_default().push(sample);
            }
        }
        // Clear the part to be counted again, so that values of two intervals do not overlap on the day the interval changes.
        if let Some(first) = hours.keys().next() {
            tx.execute("DELETE FROM hours WHERE at>=?1", [first / 3600 * 3600])?;
        }
        for (at, samples) in &hours {
            for (n, name) in COLUMNS.iter().enumerate() {
                add_hour(&tx, *at, name, &samples.iter().filter_map(|s| s[n]).collect::<Vec<_>>())?;
            }
            add_hour(&tx, *at, BUSY_CLOCK, &samples.iter().filter(|s| s[CPU].is_some_and(|c| c >= 70.0)).filter_map(|s| s[CLOCK]).collect::<Vec<_>>())?;
        }
        if let Some(first) = hours.keys().next() {
            // Clear before inserting, so that programs that dropped out of the ranking do not remain after a recount. Minutes outside the top count as 0 in the average.
            tx.execute("DELETE FROM hour_processes WHERE at>=?1", [first / 3600 * 3600])?;
            tx.execute(
                &format!("INSERT INTO hour_processes SELECT h, name, round(cpu*1.0/n), memory, round(io*1.0/n) FROM
                   (SELECT at/{step}*{step} AS h, name, sum(cpu) AS cpu, max(memory) AS memory, sum(io) AS io,
                      row_number() OVER (PARTITION BY at/{step} ORDER BY sum(cpu) DESC) AS by_cpu,
                      row_number() OVER (PARTITION BY at/{step} ORDER BY max(memory) DESC) AS by_memory,
                      row_number() OVER (PARTITION BY at/{step} ORDER BY sum(io) DESC) AS by_io
                    FROM processes WHERE at>=?1 GROUP BY h, name)
                   JOIN (SELECT at/{step}*{step} AS g, count(*) AS n FROM samples WHERE at>=?1 GROUP BY g) ON g=h
                 WHERE by_cpu<=5 OR by_memory<=3 OR by_io<=2"),
                [first],
            )?;
        }
        for (day, samples) in &days {
            let column = |name: &str| COLUMNS.iter().position(|c| *c == name).expect("only names in COLUMNS are used");
            let values = |name: &str| samples.iter().filter_map(|s| s[column(name)]).collect::<Vec<f64>>();
            let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
            let clocks: Vec<f64> = samples.iter().filter(|s| s[CPU].is_some_and(|c| c >= 70.0)).filter_map(|s| s[column("clock")]).collect();
            let limits = values("limit_pct");
            for (metric, value) in [
                ("cpu", mean(&values("cpu"))),
                ("clock", mean(&clocks).filter(|_| clocks.len() >= 5)),
                ("limited", (!limits.is_empty()).then(|| limits.iter().filter(|l| **l < 99.5).count() as f64)),
                ("free_mb", percentile(&values("free_mb"), 0.05)),
                ("commit_pct", percentile(&values("commit_pct"), 0.95)),
                ("disk_ms", percentile(&values("disk_ms"), 0.95)),
                ("disk_free_mb", percentile(&values("disk_free_mb"), 0.0)),
                ("gpu_temp", percentile(&values("gpu_temp"), 1.0)),
                ("on_min", Some(samples.len() as f64)),
            ] {
                if let Some(value) = value {
                    tx.execute("INSERT OR REPLACE INTO days VALUES(?1,?2,?3)", params![day, metric, value])?;
                }
            }
            // The worst 1% point of the day, used as the baseline for moments. A day with only a short run says nothing about the usual level.
            for (n, id) in moment::WATCHED.iter().enumerate() {
                let values: Vec<f64> = samples.iter().filter_map(|s| moment::value(s, n)).collect();
                if samples.len() >= 60 && let Some(edge) = percentile(&values, if *id == "clock" { 0.01 } else { 0.99 }) {
                    tx.execute("INSERT OR REPLACE INTO days VALUES(?1,?2,?3)", params![day, format!("edge:{id}"), edge])?;
                }
            }
            // Minutes outside the top count as 0 in the daily average.
            tx.execute(
                "INSERT OR REPLACE INTO day_processes SELECT ?1, name, sum(cpu)/10.0/?2, max(memory) FROM processes
                 WHERE at>=unixepoch(?1-0.5,'julianday','utc') AND at<unixepoch(?1+0.5,'julianday','utc') GROUP BY name",
                params![day, samples.len() as f64],
            )?;
        }
        tx.execute("DELETE FROM days WHERE metric IN ('bench_single','bench_all','bench_keep','read_ms','write_mbps','boot_s','crashes','faults')", [])?;
        // If tested several times a day, use the best value. Slow ones are often caused by other programs.
        for (metric, value) in [("bench_single", "max(single)"), ("bench_all", "max(first)"), ("bench_keep", "max(100*last/first)"), ("read_ms", "min(read_ms)"), ("write_mbps", "max(write_mbps)")] {
            tx.execute(
                &format!("INSERT INTO days SELECT julianday(date(at,'unixepoch','localtime'))+0.5, '{metric}', {value} AS v FROM benches WHERE version=?1 AND load<25 GROUP BY 1 HAVING v IS NOT NULL"),
                [bench::VERSION],
            )?;
        }
        tx.execute("INSERT INTO days SELECT julianday(date(at,'unixepoch','localtime'))+0.5, 'boot_s', avg(detail) FROM events WHERE kind='boot' GROUP BY 1", [])?;
        // A day without events is 0. Records are assumed to go back to the day of the oldest event.
        for (metric, kinds) in [("crashes", CRASHES), ("faults", FAULTS)] {
            tx.execute(
                &format!(
                    "WITH RECURSIVE all_days(d) AS (SELECT cast(julianday(date(min(at),'unixepoch','localtime'))+0.5 AS INTEGER) FROM events WHERE kind IN ({CRASHES},{FAULTS},'update')
                       UNION ALL SELECT d+1 FROM all_days WHERE d<?1)
                     INSERT INTO days SELECT d, '{metric}', (SELECT count(*) FROM events WHERE kind IN ({kinds}) AND cast(julianday(date(at,'unixepoch','localtime'))+0.5 AS INTEGER)=d)
                     FROM all_days WHERE d IS NOT NULL"
                ),
                [today],
            )?;
        }
        tx.execute("INSERT OR REPLACE INTO meta VALUES('summarized',?1)", [today])?;
        // Search before deleting, so that moments in the first 7 days are kept too.
        find_moments(&tx, today)?;
        // Keep the 1-minute values around moments. Times already checked are not checked again.
        let (expired, limit) = (meta(&tx, "expired").unwrap_or(0), now() - KEEP_SAMPLES);
        for table in ["samples", "processes"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE at>=?1 AND at<?2 AND NOT EXISTS (SELECT 1 FROM moments m WHERE {table}.at BETWEEN m.at-{AROUND} AND min(m.until,m.at+{LONGEST})+{AROUND})"),
                [expired, limit],
            )?;
        }
        tx.execute("INSERT OR REPLACE INTO meta VALUES('expired',?1)", [limit])?;
        if kept == DAILY {
            for table in ["hours", "hour_processes"] {
                tx.execute(&format!("DELETE FROM {table} WHERE at<?1"), [now() - KEEP_SAMPLES])?;
            }
        }
        tx.commit()?;
        // Each row read frees one page, so the file shrinks only if we read to the end.
        let mut vacuum = self.0.prepare("PRAGMA incremental_vacuum")?;
        let mut rows = vacuum.query([])?;
        while rows.next()?.is_some() {}
        drop(rows);
        self.0.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
    }

    fn step(&self) -> i64 {
        self.meta("step").filter(|s| STEPS.contains(s)).unwrap_or(3600)
    }

    fn today(&self) -> Result<i64> {
        self.0.query_row("SELECT cast(julianday(date('now','localtime'))+0.5 AS INTEGER)", [], |r| r.get(0))
    }

    fn days_of(&self, metric: &str, today: i64) -> Result<Vec<(i64, f64)>> {
        let mut query = self.0.prepare("SELECT day, value FROM days WHERE metric=?1 AND day<=?2 ORDER BY day")?;
        query.query_map(params![metric, today], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    pub fn verdicts(&self) -> Result<Vec<Judged>> {
        let today = self.today()?;
        METRICS.iter().map(|m| self.days_of(m.id, today).map(|days| (m, judge(m.rule, &days, today), days))).collect()
    }

    fn events(&self, filter: &str, values: impl rusqlite::Params) -> Result<Vec<Value>> {
        let sql = format!(
            "SELECT cast(julianday(date(at,'unixepoch','localtime'))+0.5 AS INTEGER) AS day, kind, name, detail, count(*), max(at) FROM events
             WHERE kind!='boot' AND {filter} GROUP BY day, kind, name, detail ORDER BY 6 DESC LIMIT 3000"
        );
        let mut query = self.0.prepare(&sql)?;
        let row = |r: &rusqlite::Row| {
            let text = |n| r.get::<_, String>(n);
            Ok(json!({ "day": r.get::<_, i64>(0)?, "kind": text(1)?, "name": text(2)?, "detail": text(3)?, "count": r.get::<_, i64>(4)? }))
        };
        query.query_map(values, row)?.collect()
    }

    /// Reads (time, value) for each on-screen metric from the summaries. Values stored more finely are reduced to one per step seconds.
    fn hourly(&self, from: i64, to: i64, step: i64) -> Result<BTreeMap<&'static str, Vec<(i64, f64)>>> {
        FINE.iter()
            .map(|(id, _, name, column)| {
                let value = match *column {
                    "high" => "max(high)",
                    "low" => "min(low)",
                    _ => "sum(mean*minutes)/sum(minutes)",
                };
                let mut query = self.0.prepare(&format!("SELECT at/?4*?4 AS t, {value} FROM hours WHERE at>=?1 AND at<?2 AND metric=?3 GROUP BY t ORDER BY t"))?;
                let points = query.query_map(params![from, to, name, step], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_>>()?;
                Ok((*id, points))
            })
            .collect()
    }

    /// Hourly values of one day and the two programs that used the most CPU at each time
    pub fn hours_of(&self, day: i64) -> Result<Value> {
        let edge = |at: f64| self.0.query_row("SELECT unixepoch(?1,'julianday','utc')", [at], |r| r.get::<_, i64>(0));
        let (from, to) = (edge(day as f64 - 0.5)?, edge(day as f64 + 0.5)?);
        let mut query = self.0.prepare(
            "SELECT p.at, n.name, p.cpu/10.0 FROM hour_processes p JOIN names n ON n.id=p.name WHERE p.at>=?1 AND p.at<?2 AND p.cpu>0 ORDER BY p.at, p.cpu DESC",
        )?;
        let mut programs: BTreeMap<i64, Vec<(String, f64)>> = BTreeMap::new();
        for row in query.query_map([from, to], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
            let (at, name, cpu) = row?;
            let list = programs.entry(at).or_default();
            if list.len() < 2 {
                list.push((name, cpu));
            }
        }
        Ok(json!({ "metrics": self.hourly(from, to, 600)?, "programs": programs }))
    }

    /// Records a moment the user just reported as slow. Repeated clicks count as one.
    pub fn mark(&self) -> Result<usize> {
        self.0.execute(
            "INSERT INTO moments SELECT ?1, ?2, ?1, NULL, NULL WHERE NOT EXISTS (SELECT 1 FROM moments WHERE kind=?2 AND at>?1-300)",
            params![now(), moment::MARKED],
        )
    }

    /// Moments, newest first, with the busiest program during each. Busy is compared by the value that fits the metric.
    fn moments(&self) -> Result<Vec<Value>> {
        let mut query = self.0.prepare(
            "SELECT at, until, kind, value, usual, (SELECT n.name FROM processes p JOIN names n ON n.id=p.name WHERE p.at BETWEEN m.at-(m.kind='mark')*300 AND m.until
               GROUP BY p.name ORDER BY CASE m.kind WHEN 'disk_ms' THEN sum(p.io) WHEN 'commit_pct' THEN max(p.memory) ELSE sum(p.cpu) END DESC LIMIT 1)
             FROM moments m ORDER BY at DESC LIMIT 500",
        )?;
        let row = |r: &rusqlite::Row| {
            Ok(json!({ "at": r.get::<_, i64>(0)?, "until": r.get::<_, i64>(1)?, "kind": r.get::<_, String>(2)?, "value": r.get::<_, Option<f64>>(3)?, "usual": r.get::<_, Option<f64>>(4)?, "program": r.get::<_, Option<String>>(5)? }))
        };
        query.query_map([], row)?.collect()
    }

    /// The 1-minute values around one moment and the programs busy at the time
    pub fn moment(&self, at: i64) -> Result<Value> {
        let until: i64 = self.0.query_row("SELECT min(max(until),?1+?2) FROM moments WHERE at=?1", [at, LONGEST], |r| r.get(0))?;
        let (from, to) = (at - AROUND, until + AROUND);
        let mut metrics = BTreeMap::new();
        for id in moment::WATCHED.into_iter().chain(["cpu"]) {
            let busy = if id == "clock" { " AND cpu>=70" } else { "" };
            let mut query = self.0.prepare(&format!("SELECT at, {id} FROM samples WHERE at BETWEEN ?1 AND ?2 AND {id} IS NOT NULL{busy} ORDER BY at"))?;
            let points = query.query_map([from, to], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<(i64, f64)>>>()?;
            metrics.insert(id, points);
        }
        let mut query = self.0.prepare(
            "SELECT n.name, sum(p.cpu)/10.0/(SELECT max(count(*),1) FROM samples WHERE at BETWEEN ?1 AND ?2) AS cpu, max(p.memory), max(p.io)
             FROM processes p JOIN names n ON n.id=p.name WHERE p.at BETWEEN ?1 AND ?2 GROUP BY p.name ORDER BY cpu DESC LIMIT 8",
        )?;
        let programs: Vec<Value> = query
            .query_map([from, to], |r| Ok(json!({ "name": r.get::<_, String>(0)?, "cpu": r.get::<_, f64>(1)?, "memory": r.get::<_, i64>(2)?, "io": r.get::<_, i64>(3)? })))?
            .collect::<Result<_>>()?;
        let near = self.events(&format!("kind IN ({CHANGES}) AND at BETWEEN ?1-3*86400 AND ?1+86400"), [at])?;
        let day: i64 = self.0.query_row("SELECT cast(julianday(date(?1,'unixepoch','localtime'))+0.5 AS INTEGER)", [at], |r| r.get(0))?;
        Ok(json!({ "day": day, "from": from, "to": to, "metrics": metrics, "programs": programs, "near": near }))
    }

    /// Everything sent to the performance screen
    pub fn view(&self) -> Result<Value> {
        let today = self.today()?;
        let mut hours: BTreeMap<&str, Vec<(i64, f64)>> = BTreeMap::new();
        let mut week = self.hourly(now() - 7 * 86_400, i64::MAX, 3600)?;
        for (id, value, ..) in FINE {
            let sql = format!("SELECT at/600*600 AS t, {value} AS v FROM samples WHERE at>?1 GROUP BY t HAVING v IS NOT NULL ORDER BY t");
            let mut query = self.0.prepare(&sql)?;
            hours.insert(id, query.query_map([now() - 86_400], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_>>()?);
        }
        let mut metrics = vec![];
        for (m, verdict, days) in self.verdicts()? {
            let near = match verdict.since {
                Some(since) => self.events(
                    &format!("kind IN ({CHANGES}) AND at>=unixepoch(?1-3.5,'julianday','utc') AND at<unixepoch(?1+0.5,'julianday','utc')"),
                    [since],
                )?,
                None => vec![],
            };
            metrics.push(Shown { id: m.id, label: pick(m.label), unit: pick(m.unit), about: pick(m.about), verdict, near, days, hours: hours.remove(m.id).unwrap_or_default(), week: week.remove(m.id).unwrap_or_default(), fine: FINE.iter().any(|f| f.0 == m.id) });
        }
        let mut query = self.0.prepare(
            "SELECT n.name, sum(CASE WHEN day>?1-7 THEN cpu END)/r.days AS recent, sum(CASE WHEN day<=?1-7 THEN cpu END)/r.earlier, max(CASE WHEN day>?1-7 THEN memory END)
             FROM day_processes p JOIN names n ON n.id=p.name,
               (SELECT count(CASE WHEN day>?1-7 THEN 1 END)*1.0 AS days, nullif(count(CASE WHEN day<=?1-7 THEN 1 END),0)*1.0 AS earlier FROM days WHERE metric='on_min' AND day>?1-37) r
             WHERE day>?1-37 GROUP BY n.name HAVING recent>0 ORDER BY recent DESC LIMIT 10",
        )?;
        let programs: Vec<Value> = query
            .query_map([today], |r| {
                Ok(json!({ "name": r.get::<_, String>(0)?, "cpu": r.get::<_, f64>(1)?, "before": r.get::<_, Option<f64>>(2)?, "memory": r.get::<_, Option<f64>>(3)? }))
            })?
            .collect::<Result<_>>()?;
        let bench: Option<(i64, f64)> = self.0.query_row("SELECT at, load FROM benches ORDER BY at DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let since: Option<i64> = self.0.query_row("SELECT min(day) FROM days WHERE metric='on_min'", [], |r| r.get(0))?;
        let learned: i64 = self.0.query_row("SELECT count(*) FROM days WHERE metric='edge:commit_pct' AND day>?1-30", [today], |r| r.get(0))?;
        let learning = (moment::LEARN as i64 - learned).max(0);
        Ok(json!({ "today": today, "since": since, "step": self.step(), "moments": self.moments()?, "learning": learning, "bench": bench, "metrics": metrics, "programs": programs, "events": self.events("1", [])? }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When the window and the collector summarize and write at the same time
    #[test]
    fn two_writers_wait_for_each_other() {
        let temp = Temp::new("writers");
        Store::open(&temp.0).unwrap();
        std::thread::scope(|s| {
            for writer in 0..2 {
                let folder = &temp.0;
                s.spawn(move || {
                    let mut store = Store::open(folder).unwrap();
                    for n in 0..40 {
                        store.add_sample(now() - n * 2 - writer, &sample(50.0, 100.0), &[]).unwrap();
                        store.summarize().unwrap();
                    }
                });
            }
        });
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("knoll-perf-{name}-{}", std::process::id())))
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample(cpu: f64, clock: f64) -> Sample {
        std::array::from_fn(|n| Some([cpu, clock].get(n).copied().unwrap_or(1.0)))
    }

    fn day_value(store: &Store, metric: &str, day: i64) -> Option<f64> {
        store.days_of(metric, i64::MAX).unwrap().into_iter().find(|d| d.0 == day).map(|d| d.1)
    }

    #[test]
    fn days_keep_what_expired_samples_said() {
        let temp = Temp::new("days");
        let mut store = Store::open(&temp.0).unwrap();
        let today = store.today().unwrap();
        // Insert around noon, so that they fall on the same day whatever time the test runs.
        let noon = |day: i64| store.0.query_row("SELECT unixepoch(?1,'julianday','utc')", [day as f64], |r| r.get::<_, i64>(0)).unwrap();
        let (old, recent) = (noon(today - 40), noon(today - 1));
        for minute in 0..10 {
            let busy = [("game.exe".to_string(), Process { cpu: 50.0, memory_mb: 100.0, io_kb: 0.0 })];
            store.add_sample(old + minute * 60, &sample(80.0, 110.0), &busy).unwrap();
            store.add_sample(recent + minute * 60, &sample(if minute < 5 { 10.0 } else { 90.0 }, 100.0), &busy[..usize::from(minute < 5)]).unwrap();
        }
        store.add_event(recent, "crash", "a.exe", "").unwrap();
        store.summarize().unwrap();
        store.summarize().unwrap();
        assert_eq!(day_value(&store, "clock", today - 40), Some(110.0));
        assert_eq!(day_value(&store, "cpu", today - 1), Some(50.0));
        assert_eq!((day_value(&store, "crashes", today - 1), day_value(&store, "crashes", today)), (Some(1.0), Some(0.0)));
        let count = |table: &str| store.0.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((count("samples"), count("day_processes")), (10, 2));
        let view = store.view().unwrap();
        assert_eq!(view["programs"][0]["cpu"], 25.0);
        // Even 40 days ago, where 1-minute values are gone, can be viewed by hour. Minutes outside the top count as 0.
        let then = store.hours_of(today - 40).unwrap();
        assert_eq!((&then["metrics"]["clock"], &then["programs"][old.to_string()]), (&json!([[old, 110.0]]), &json!([["game.exe", 50.0]])));
        let last = store.hours_of(today - 1).unwrap();
        assert_eq!((&last["metrics"]["cpu"], &last["programs"][recent.to_string()]), (&json!([[recent, 50.0]]), &json!([["game.exe", 25.0]])));
        let worst = |metric: &str| store.0.query_row("SELECT low, high, worst, minutes FROM hours WHERE at=?1 AND metric=?2", params![recent, metric], |r| Ok((r.get::<_, f64>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?, r.get::<_, i64>(3)?))).unwrap();
        assert_eq!((worst("cpu"), worst(BUSY_CLOCK)), ((10.0, 90.0, 90.0, 10), (100.0, 100.0, 100.0, 5)));
        // After a change to 10 minutes, no hourly values are mixed into the recounted day.
        store.set_meta("step", Some(600)).unwrap();
        store.set_meta("summarized", Some(today - 1)).unwrap();
        store.add_sample(recent + 900, &sample(30.0, 100.0), &[]).unwrap();
        store.summarize().unwrap();
        assert_eq!(store.hours_of(today - 1).unwrap()["metrics"]["cpu"], json!([[recent, 50.0], [recent + 600, 30.0]]));
        // After a change to one day, only hourly values older than 7 days are deleted and daily summaries remain.
        store.set_meta("step", Some(DAILY)).unwrap();
        store.summarize().unwrap();
        assert_eq!(store.hours_of(today - 40).unwrap()["programs"], json!({}));
        // Values already counted within the last 7 days are kept as they are.
        assert_eq!(store.hours_of(today - 1).unwrap()["metrics"]["cpu"].as_array().unwrap().len(), 2);
        assert_eq!((day_value(&store, "clock", today - 40), store.view().unwrap()["step"].as_i64()), (Some(110.0), Some(DAILY)));
        assert_eq!(store.0.query_row("PRAGMA freelist_count", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn moments_wait_a_week_then_look_back_and_outlive_samples() {
        let temp = Temp::new("moments");
        let mut store = Store::open(&temp.0).unwrap();
        let start = now() / 60 * 60;
        let count = |store: &Store, sql: &str| store.0.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        // 90 minutes a day. The disk was stuck for 5 minutes in the middle, three days ago.
        let fill = |store: &mut Store, days: std::ops::RangeInclusive<i64>| {
            for (day, minute) in days.flat_map(|d| (0..90).map(move |m| (d, m))) {
                let mut values = sample(20.0, 110.0);
                values[COLUMNS.iter().position(|c| *c == "disk_ms").unwrap()] = Some(if day == 3 && (40..45).contains(&minute) { 80.0 } else { 1.0 });
                let busy = [("sync.exe".to_string(), Process { cpu: 5.0, memory_mb: 10.0, io_kb: 900.0 }), ("game.exe".to_string(), Process { cpu: 60.0, memory_mb: 900.0, io_kb: 0.0 })];
                store.add_sample(start - day * DAILY - (89 - minute) * 60, &values, &busy).unwrap();
            }
        };
        fill(&mut store, 2..=5);
        store.summarize().unwrap();
        let early = store.view().unwrap();
        assert!(early["moments"].as_array().unwrap().is_empty() && early["learning"].as_i64().unwrap() > 0);
        fill(&mut store, 0..=1);
        fill(&mut store, 6..=6);
        for day in 7..=12 {
            store.0.execute("INSERT INTO days VALUES(?1,'edge:disk_ms',1.0)", [store.today().unwrap() - day]).unwrap();
        }
        store.summarize().unwrap();
        store.summarize().unwrap();
        let found = store.moments().unwrap();
        let at = start - 3 * DAILY - 49 * 60;
        assert_eq!(found.len(), 1);
        assert_eq!((found[0]["at"].as_i64(), found[0]["until"].as_i64(), found[0]["kind"].as_str(), found[0]["program"].as_str()), (Some(at), Some(at + 240), Some("disk_ms"), Some("sync.exe")));
        // After seven days, 15 minutes on each side remain and the rest is deleted.
        for table in ["samples", "processes", "moments"] {
            store.0.execute(&format!("UPDATE {table} SET at=at-30*86400"), []).unwrap();
        }
        store.0.execute("UPDATE moments SET until=until-30*86400", []).unwrap();
        store.set_meta("expired", None).unwrap();
        store.summarize().unwrap();
        assert_eq!(count(&store, "SELECT count(*) FROM samples"), 35);
        let kept = store.moment(at - 30 * DAILY).unwrap();
        assert_eq!((kept["metrics"]["disk_ms"].as_array().unwrap().len(), kept["programs"][0]["name"].as_str()), (35, Some("game.exe")));
        // Repeated clicks make one moment, and searching again does not delete it.
        assert_eq!((store.mark().unwrap(), store.mark().unwrap()), (1, 0));
        store.summarize().unwrap();
        assert_eq!(store.moments().unwrap()[0]["kind"], moment::MARKED);
    }

    #[test]
    fn snapshots_report_changes_but_not_the_first_look_or_failures() {
        let temp = Temp::new("snapshots");
        let mut store = Store::open(&temp.0).unwrap();
        let list = |items: &[(&str, &str)]| items.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<BTreeMap<_, _>>();
        store.snapshot("app", &list(&[("A", "1"), ("B", "1")])).unwrap();
        store.snapshot("app", &list(&[])).unwrap();
        assert!(store.events("1", []).unwrap().is_empty());
        store.snapshot("app", &list(&[("A", "2"), ("C", "1")])).unwrap();
        let mut found: Vec<String> = store.events("1", []).unwrap().iter().map(|e| format!("{} {}", e["name"], e["detail"])).collect();
        found.sort();
        assert_eq!(found, [r#""A" "1에서 2""#, r#""B" "삭제""#, r#""C" "추가 1""#]);
    }

    #[test]
    fn hardware_file_fills_disk_and_boot_days() {
        let temp = Temp::new("hardware");
        let mut store = Store::open(&temp.0).unwrap();
        let file = temp.0.join("hardware.json");
        for (at, heat) in [(now() - 1, 50), (now(), 40)] {
            std::fs::write(&file, format!(r#"{{"at":{at},"disks":[{{"temp":{heat},"wear":3}},{{"temp":null,"wear":null}}],"boots":[[{},21.5]]}}"#, now() - 86_400)).unwrap();
            store.read_hardware(&file).unwrap();
        }
        store.summarize().unwrap();
        let today = store.today().unwrap();
        assert_eq!((day_value(&store, "ssd_temp", today), day_value(&store, "ssd_wear", today)), (Some(50.0), Some(3.0)));
        assert_eq!(day_value(&store, "boot_s", today - 1), Some(21.5));
    }
}
