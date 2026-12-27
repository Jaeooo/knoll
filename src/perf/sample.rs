//! 지금 상태를 한 번 재는 코드. 1분마다 부르므로 다른 프로그램을 띄우지 않고 Windows 함수만 쓴다.
use std::collections::HashMap;
use std::time::{Duration, SystemTime};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::STATUS_INFO_LENGTH_MISMATCH;
use windows::Win32::System::Performance::*;
use windows::core::PCWSTR;

/// 값을 읽지 못하면 None이다. 순서는 COLUMNS와 같다.
pub type Sample = [Option<f64>; COLUMNS.len()];

/// 1분 값의 열. 앞의 COUNTERS.len()개는 Windows 성능 카운터에서, 나머지는 GPU에서 읽는다.
pub const COLUMNS: [&str; 12] =
    ["cpu", "clock", "limit_pct", "queue", "free_mb", "commit_pct", "disk_ms", "disk_queue", "disk_free_mb", "gpu_temp", "gpu_fan", "gpu_power"];
pub const CPU: usize = 0;
pub const CLOCK: usize = 1;

const COUNTERS: [(&str, f64); 9] = [
    (r"\Processor Information(_Total)\% Processor Time", 1.0),
    (r"\Processor Information(_Total)\% Processor Performance", 1.0),
    (r"\Processor Information(_Total)\% Performance Limit", 1.0),
    (r"\System\Processor Queue Length", 1.0),
    (r"\Memory\Available MBytes", 1.0),
    (r"\Memory\% Committed Bytes In Use", 1.0),
    (r"\PhysicalDisk(_Total)\Avg. Disk sec/Transfer", 1000.0),
    (r"\PhysicalDisk(_Total)\Avg. Disk Queue Length", 1.0),
    // Windows가 든 드라이브만 본다. Counters::new가 글자를 채운다.
    (r"\LogicalDisk({drive})\Free Megabytes", 1.0),
];

/// 앞서 읽은 때부터 지금까지의 평균을 돌려주는 카운터 묶음
pub struct Counters {
    query: PDH_HQUERY,
    counters: Vec<Option<PDH_HCOUNTER>>,
}

impl Counters {
    pub fn new() -> Option<Self> {
        let drive = std::env::var("SystemDrive").unwrap_or("C:".into());
        let mut query = PDH_HQUERY::default();
        // SAFETY: 나가는 포인터는 모두 이 함수의 살아 있는 변수이다. 카운터 이름은 언어와 상관없는 영어 이름이다.
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let add = |(path, _): &(&str, f64)| {
                let path: Vec<u16> = path.replace("{drive}", &drive).encode_utf16().chain([0]).collect();
                let mut counter = PDH_HCOUNTER::default();
                (PdhAddEnglishCounterW(query, PCWSTR(path.as_ptr()), 0, &mut counter) == 0).then_some(counter)
            };
            let counters = COUNTERS.iter().map(add).collect();
            PdhCollectQueryData(query);
            Some(Self { query, counters })
        }
    }

    pub fn read(&mut self) -> Vec<Option<f64>> {
        // SAFETY: query와 counter는 Drop 전까지 유효하다.
        unsafe {
            PdhCollectQueryData(self.query);
            // 0x8000은 PDH_FMT_NOCAP100이다. 없으면 기본 클럭을 넘는 값이 100에서 잘린다.
            let read = |(counter, (_, scale)): (&Option<PDH_HCOUNTER>, &(&str, f64))| {
                let mut value = PDH_FMT_COUNTERVALUE::default();
                let format = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
                (PdhGetFormattedCounterValue((*counter)?, format, None, &mut value) == 0).then(|| value.Anonymous.doubleValue * scale)
            };
            self.counters.iter().zip(&COUNTERS).map(read).collect()
        }
    }

    pub fn sample(&mut self, on_battery: bool) -> Sample {
        // 배터리로 쓸 때 물으면 쉬던 외장 GPU를 깨울 수 있다.
        let gpu = if on_battery { [None; 3] } else { gpu() };
        let mut values = self.read().into_iter().chain(gpu);
        std::array::from_fn(|_| values.next().flatten())
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: new에서 연 query를 한 번만 닫는다.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// 가장 뜨거운 GPU의 온도(°C), 팬(RPM), 전력(한도의 %). 작업 관리자와 같은 자리에서 읽어 제조사를 가리지 않는다.
fn gpu() -> [Option<f64>; 3] {
    let mut list = D3DKMT_ENUMADAPTERS::default();
    let mut found = [None; 3];
    // SAFETY: 구조체는 호출이 끝날 때까지 살아 있고, 크기를 함께 넘긴다. 연 어댑터는 모두 닫는다.
    unsafe {
        if D3DKMTEnumAdapters(&mut list).is_err() {
            return found;
        }
        for adapter in list.Adapters.iter().take(list.NumAdapters as usize) {
            let mut data = D3DKMT_ADAPTER_PERFDATA::default();
            let mut ask = D3DKMT_QUERYADAPTERINFO {
                hAdapter: adapter.hAdapter,
                Type: KMTQAITYPE_ADAPTERPERFDATA,
                pPrivateDriverData: (&raw mut data).cast(),
                PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
            };
            let temperature = if D3DKMTQueryAdapterInfo(&mut ask).is_ok() { f64::from(data.Temperature) / 10.0 } else { 0.0 };
            // 온도를 알리지 않는 드라이버는 0을 돌려준다.
            if temperature > 0.0 && temperature < 150.0 && found[0].is_none_or(|t| temperature > t) {
                found = [Some(temperature), Some(f64::from(data.FanRPM)), Some(f64::from(data.Power) / 10.0)];
            }
            let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: adapter.hAdapter });
        }
    }
    found
}

// ---- 프로세스

/// 이름이 같은 프로세스를 더한 값
#[derive(Default, Clone, Copy, Debug)]
pub struct Process {
    /// PC 전체 CPU의 %
    pub cpu: f64,
    pub memory_mb: f64,
    /// 초당 KB. 디스크 말고도 프로그램이 읽고 쓴 것이 모두 들어 있다.
    pub io_kb: f64,
}

/// 프로세스마다 번호와 시작 시각으로 구분한 누적 (CPU 100ns, 읽고 쓴 바이트)
type Totals = HashMap<(usize, i64), (i64, i64)>;

pub struct Processes {
    before: Totals,
    at: SystemTime,
}

/// SYSTEM_PROCESS_INFORMATION의 64비트 배치. windows 크레이트의 정의는 필요한 칸을 가린다.
#[repr(C)]
struct Entry {
    next: u32,
    threads: u32,
    private_working_set: i64,
    _faults: [u32; 2],
    _cycles: u64,
    created: i64,
    user: i64,
    kernel: i64,
    name_bytes: u16,
    _name_max: u16,
    name: *const u16,
    _priority: i32,
    id: usize,
    _middle: [usize; 15],
    _operations: [i64; 3],
    read: i64,
    written: i64,
    _other: i64,
}
const _: () = assert!(size_of::<Entry>() == 256 && std::mem::offset_of!(Entry, read) == 232);

/// 실행 중인 프로세스의 (번호, 이름, 시작 시각)
pub fn each_process(mut visit: impl FnMut(usize, &str, i64)) {
    entries(|entry, name| visit(entry.id, name, entry.created));
}

fn entries(mut visit: impl FnMut(&Entry, &str)) {
    let mut buffer = vec![0u64; 1 << 17];
    // SAFETY: 버퍼는 8바이트로 정렬돼 있고 크기를 함께 넘긴다. 각 칸의 위치는 Windows가 준 next만 따른다.
    unsafe {
        let mut size = 0;
        loop {
            let status = NtQuerySystemInformation(SystemProcessInformation, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut size);
            if status == STATUS_INFO_LENGTH_MISMATCH && buffer.len() < 1 << 23 {
                buffer.resize(buffer.len() * 2, 0);
            } else if status.is_err() {
                return;
            } else {
                break;
            }
        }
        let mut at = buffer.as_ptr().cast::<u8>();
        loop {
            let entry = &*at.cast::<Entry>();
            // 0번은 쉬는 시간을 세는 자리이다.
            if entry.id != 0 {
                let name = if entry.name.is_null() { &[][..] } else { std::slice::from_raw_parts(entry.name, entry.name_bytes as usize / 2) };
                visit(entry, &String::from_utf16_lossy(name));
            }
            if entry.next == 0 {
                break;
            }
            at = at.add(entry.next as usize);
        }
    }
}

impl Processes {
    pub fn new() -> Self {
        let mut first = Self { before: Totals::new(), at: SystemTime::now() };
        first.read();
        first
    }

    /// 앞서 읽은 때부터 지금까지 쓴 양
    pub fn read(&mut self) -> HashMap<String, Process> {
        let elapsed = self.at.elapsed().unwrap_or_default().max(Duration::from_millis(1)).as_secs_f64();
        self.at = SystemTime::now();
        let cores = std::thread::available_parallelism().map_or(1.0, |n| n.get() as f64);
        let (mut now, mut found) = (Totals::new(), HashMap::<String, Process>::new());
        entries(|entry, name| {
            let totals = (entry.user + entry.kernel, entry.read + entry.written);
            let id = (entry.id, entry.created);
            // 구간 안에 새로 생긴 프로세스는 처음부터 센다.
            let (cpu, io) = self.before.get(&id).copied().unwrap_or_default();
            now.insert(id, totals);
            let process = found.entry(name.into()).or_default();
            process.cpu += (totals.0 - cpu).max(0) as f64 / 1e7 / elapsed / cores * 100.0;
            process.io_kb += (totals.1 - io).max(0) as f64 / 1024.0 / elapsed;
            process.memory_mb += entry.private_working_set as f64 / 1_048_576.0;
        });
        self.before = now;
        found
    }
}

/// 어느 하나라도 많이 쓴 프로그램만 남긴다. CPU 5개, 메모리 3개, 입출력 2개에서 겹치는 것은 한 번만 센다.
pub fn busiest(found: HashMap<String, Process>) -> Vec<(String, Process)> {
    let mut all: Vec<(String, Process)> = found.into_iter().collect();
    let mut kept = 0;
    for (count, value) in [(5, (|p| p.cpu) as fn(&Process) -> f64), (3, |p| p.memory_mb), (2, |p| p.io_kb)] {
        all[kept..].sort_by(|a, b| value(&b.1).total_cmp(&value(&a.1)));
        kept = (kept + count).min(all.len());
    }
    all.truncate(kept);
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};

    fn system_times() -> (u64, u64) {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: 나가는 포인터는 모두 살아 있는 변수이다.
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.unwrap();
        let number = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        (number(idle), number(kernel) + number(user))
    }

    /// 서로 다른 세 방법으로 잰 CPU 사용률이 비슷해야 한다. 어느 PC에서나 돌도록 값의 범위만 본다.
    #[test]
    fn cpu_agrees_across_sources() {
        // 가상 PC는 클럭을 알려 주지 않고 부하도 크게 흔들린다.
        if std::env::var_os("CI").is_some() {
            return;
        }
        let (mut counters, mut processes, before) = (Counters::new().unwrap(), Processes::new(), system_times());
        std::thread::sleep(Duration::from_secs(3));
        let (sample, found, after) = (counters.sample(false), processes.read(), system_times());
        let times = 100.0 * (1.0 - (after.0 - before.0) as f64 / (after.1 - before.1) as f64);
        let sum: f64 = found.values().map(|p| p.cpu).sum();
        println!("pdh={:?} times={times:.1} processes={sum:.1}", sample[CPU]);
        COLUMNS.iter().zip(sample).for_each(|(name, value)| println!("  {name}: {value:?}"));
        busiest(found).iter().for_each(|(name, p)| println!("  {name}: {p:.1?}"));
        assert!((sample[CPU].unwrap() - times).abs() < 15.0 && (sum - times).abs() < 15.0);
        assert!(sample[CLOCK].unwrap() > 1.0);
    }

    #[test]
    fn busiest_keeps_leaders_of_each_kind_once() {
        let process = |cpu, memory_mb, io_kb| Process { cpu, memory_mb, io_kb };
        let mut found: HashMap<String, Process> = (0..20).map(|n| (format!("p{n}"), process(f64::from(n), 1.0, 1.0))).collect();
        found.insert("memory".into(), process(0.0, 900.0, 0.0));
        found.insert("io".into(), process(0.0, 0.0, 900.0));
        let names: Vec<String> = busiest(found).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names.len(), 10);
        assert!(["p19", "p15", "memory", "io"].iter().all(|n| names.iter().any(|x| x == n)));
    }
}
