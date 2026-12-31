//! 언제나 같은 양의 일을 시켜 걸린 시간을 재는 시험. 평소 사용량과 상관없이 과거와 바로 비교할 수 있다.
use super::sample::{CLOCK, Counters};
use std::fs::OpenOptions;
use std::hint::black_box;
use std::io::{Seek, SeekFrom, Write, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_NO_BUFFERING, FILE_FLAG_WRITE_THROUGH};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

/// 계산이나 컴파일러가 바뀌어 점수를 비교할 수 없게 되면 올린다. 판정은 같은 번호끼리만 한다.
pub const VERSION: i64 = 1;

pub struct Plan {
    pub single: Duration,
    pub all: Duration,
    /// 처음과 끝에서 비교할 구간의 길이
    pub window: Duration,
    pub file_mb: usize,
}

pub const PLAN: Plan = Plan { single: Duration::from_secs(5), all: Duration::from_secs(120), window: Duration::from_secs(10), file_mb: 128 };

/// 계산 속도의 단위는 초당 백만 묶음, 클럭은 기본 클럭의 %이다.
#[derive(Debug)]
pub struct Score {
    pub single: f64,
    pub first: f64,
    pub last: f64,
    pub clock_first: Option<f64>,
    pub clock_last: Option<f64>,
    pub disk: Option<Disk>,
}

#[derive(Debug)]
pub struct Disk {
    pub write_mbps: f64,
    pub read_ms: f64,
}

/// `stop`이 참이 되면 바로 멈추고 None을 돌려준다.
pub fn run(plan: &Plan, folder: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Option<Score> {
    // SAFETY: 이 스레드가 끝나거나 아래에서 되돌릴 때까지 PC가 잠들지 않게 할 뿐이다.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let score = measure(plan, folder, stop);
    // SAFETY: 위와 같다.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    score
}

fn measure(plan: &Plan, folder: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Option<Score> {
    let disk = disk(folder, plan.file_mb, stop);
    let single = compute(1, plan.single, plan.single, stop)?.0;
    let threads = thread::available_parallelism().map_or(1, |n| n.get());
    let (first, last, clock_first, clock_last) = compute(threads, plan.all, plan.window, stop)?;
    Some(Score { single, first, last, clock_first, clock_last, disk })
}

/// (처음 구간의 속도, 마지막 구간의 속도, 두 구간의 클럭)
fn compute(threads: usize, length: Duration, window: Duration, stop: &(dyn Fn() -> bool + Sync)) -> Option<(f64, f64, Option<f64>, Option<f64>)> {
    let (finished, done) = (AtomicBool::new(false), AtomicU64::new(0));
    thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while !finished.load(Ordering::Relaxed) {
                    block();
                    done.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        // 카운터를 여는 데 오래 걸리는 PC가 있어 그 시간은 재는 구간에 넣지 않는다.
        let mut clock = Counters::new();
        let start = Instant::now();
        let mut window_speed = |until: Duration| {
            let (from, before) = (Instant::now(), done.load(Ordering::Relaxed));
            clock.as_mut().map(Counters::read);
            while start.elapsed() < until {
                if stop() {
                    return None;
                }
                thread::sleep(Duration::from_millis(50));
            }
            let speed = (done.load(Ordering::Relaxed) - before) as f64 * BLOCK as f64 / 1e6 / from.elapsed().as_secs_f64();
            Some((speed, clock.as_mut().and_then(|c| c.read()[CLOCK])))
        };
        let mut run = || {
            let first = window_speed(window)?;
            if length <= window {
                return Some((first.0, first.0, first.1, first.1));
            }
            window_speed(length - window)?;
            let last = window_speed(length)?;
            Some((first.0, last.0, first.1, last.1))
        };
        let result = run();
        finished.store(true, Ordering::Relaxed);
        result
    })
}

const BLOCK: usize = 20_000;

/// 값이 1 근처에 머물러 언제 재도 같은 양의 일을 한다.
fn block() {
    let mut lanes: [f64; 32] = black_box(std::array::from_fn(|n| 1.0 + n as f64 * 1e-3));
    for _ in 0..BLOCK {
        for x in &mut lanes {
            *x = *x * 0.999_999 + 0.000_001;
        }
    }
    black_box(lanes);
}

/// 메모리에 담아 둔 사본이 아니라 디스크의 속도를 재려고 Windows의 캐시를 거치지 않는다.
fn disk(folder: &Path, megabytes: usize, stop: &(dyn Fn() -> bool + Sync)) -> Option<Disk> {
    #[derive(Clone, Copy)]
    #[repr(C, align(4096))]
    struct Page([u8; 4096]);
    let mut random = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random
    };
    // 압축하는 드라이브에서도 실제로 쓰도록 무작위 값으로 채운다.
    let mut pages = vec![Page([0; 4096]); 256];
    pages.iter_mut().flat_map(|p| p.0.as_chunks_mut::<8>().0).for_each(|c| *c = next().to_le_bytes());
    // SAFETY: Page는 4096바이트 배열 하나뿐이라 빈틈이 없다.
    let bytes = unsafe { std::slice::from_raw_parts_mut(pages.as_mut_ptr().cast::<u8>(), pages.len() * 4096) };
    // 도중에 꺼져도 남지 않게 닫힐 때 Windows가 지운다.
    let flags = FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH | FILE_FLAG_DELETE_ON_CLOSE;
    let path = folder.join("knoll-bench.tmp");
    let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(true).custom_flags(flags.0).open(path).ok()?;
    let start = Instant::now();
    for _ in 0..megabytes {
        if stop() {
            return None;
        }
        file.write_all(bytes).ok()?;
    }
    let write_mbps = megabytes as f64 / start.elapsed().as_secs_f64();
    const READS: u32 = 4000;
    let start = Instant::now();
    for _ in 0..READS {
        file.seek(SeekFrom::Start(next() % (megabytes as u64 * 256) * 4096)).ok()?;
        file.read_exact(&mut bytes[..4096]).ok()?;
    }
    Some(Disk { write_mbps, read_ms: start.elapsed().as_secs_f64() * 1000.0 / f64::from(READS) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_and_stops() {
        let plan = Plan { single: Duration::from_millis(200), all: Duration::from_millis(600), window: Duration::from_millis(200), file_mb: 4 };
        let folder = std::env::temp_dir().join(format!("knoll-bench-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let score = run(&plan, &folder, &|| false).unwrap();
        println!("{score:?}");
        assert!(score.single > 0.0 && score.last > 0.0 && score.disk.unwrap().read_ms > 0.0);
        assert!(run(&plan, &folder, &|| true).is_none());
        // 시험 파일이 남아 있으면 폴더를 지울 수 없다.
        std::fs::remove_dir(&folder).unwrap();
    }
}
