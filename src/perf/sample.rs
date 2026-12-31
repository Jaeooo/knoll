//! Measures the current state once. It runs every minute, so it uses only Windows functions and starts no other program.
use std::collections::HashMap;
use std::time::{Duration, SystemTime};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::STATUS_INFO_LENGTH_MISMATCH;
use windows::Win32::System::Performance::*;
use windows::core::PCWSTR;

/// None if the value could not be read. The order matches COLUMNS.
pub type Sample = [Option<f64>; COLUMNS.len()];

/// Columns of the 1-minute values. The first COUNTERS.len() come from Windows performance counters, the rest from the GPU.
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
    // Looks only at the drive that holds Windows. Counters::new fills in the letter.
    (r"\LogicalDisk({drive})\Free Megabytes", 1.0),
];

/// A set of counters that returns averages since the previous read
pub struct Counters {
    query: PDH_HQUERY,
    counters: Vec<Option<PDH_HCOUNTER>>,
}

impl Counters {
    pub fn new() -> Option<Self> {
        let drive = std::env::var("SystemDrive").unwrap_or("C:".into());
        let mut query = PDH_HQUERY::default();
        // SAFETY: every out pointer is a live variable in this function. Counter names are the English ones, which work in any language.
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
        // SAFETY: query and counter are valid until Drop.
        unsafe {
            PdhCollectQueryData(self.query);
            // 0x8000 is PDH_FMT_NOCAP100. Without it, values above the base clock are cut off at 100.
            let read = |(counter, (_, scale)): (&Option<PDH_HCOUNTER>, &(&str, f64))| {
                let mut value = PDH_FMT_COUNTERVALUE::default();
                let format = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
                (PdhGetFormattedCounterValue((*counter)?, format, None, &mut value) == 0).then(|| value.Anonymous.doubleValue * scale)
            };
            self.counters.iter().zip(&COUNTERS).map(read).collect()
        }
    }

    pub fn sample(&mut self, on_battery: bool) -> Sample {
        // Asking while on battery can wake a sleeping discrete GPU.
        let gpu = if on_battery { [None; 3] } else { gpu() };
        let mut values = self.read().into_iter().chain(gpu);
        std::array::from_fn(|_| values.next().flatten())
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: closes the query opened in new exactly once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// Temperature (°C), fan (RPM) and power (% of the limit) of the hottest GPU. Read from the same place as Task Manager, so it works for any vendor.
fn gpu() -> [Option<f64>; 3] {
    let mut list = D3DKMT_ENUMADAPTERS::default();
    let mut found = [None; 3];
    // SAFETY: the structs live until the call ends, and their sizes are passed along. Every opened adapter is closed.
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
            // A driver that does not report temperature returns 0.
            if temperature > 0.0 && temperature < 150.0 && found[0].is_none_or(|t| temperature > t) {
                found = [Some(temperature), Some(f64::from(data.FanRPM)), Some(f64::from(data.Power) / 10.0)];
            }
            let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: adapter.hAdapter });
        }
    }
    found
}

// ---- Processes

/// Totals of the processes with the same name
#[derive(Default, Clone, Copy, Debug)]
pub struct Process {
    /// % of the whole PC's CPU
    pub cpu: f64,
    pub memory_mb: f64,
    /// KB per second. Includes everything the program read and wrote, not only on disk.
    pub io_kb: f64,
}

/// Running totals of (CPU in 100ns, bytes read and written) for each process, identified by ID and start time
type Totals = HashMap<(usize, i64), (i64, i64)>;

pub struct Processes {
    before: Totals,
    at: SystemTime,
}

/// The 64-bit layout of SYSTEM_PROCESS_INFORMATION. The windows crate's definition hides fields we need.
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

/// (ID, name, start time) of the running processes
pub fn each_process(mut visit: impl FnMut(usize, &str, i64)) {
    entries(|entry, name| visit(entry.id, name, entry.created));
}

fn entries(mut visit: impl FnMut(&Entry, &str)) {
    let mut buffer = vec![0u64; 1 << 17];
    // SAFETY: the buffer is 8-byte aligned and its size is passed along. Entry positions follow only the next value given by Windows.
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
            // Number 0 is where idle time is counted.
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

    /// Amount used since the previous read
    pub fn read(&mut self) -> HashMap<String, Process> {
        let elapsed = self.at.elapsed().unwrap_or_default().max(Duration::from_millis(1)).as_secs_f64();
        self.at = SystemTime::now();
        let cores = std::thread::available_parallelism().map_or(1.0, |n| n.get() as f64);
        let (mut now, mut found) = (Totals::new(), HashMap::<String, Process>::new());
        entries(|entry, name| {
            let totals = (entry.user + entry.kernel, entry.read + entry.written);
            let id = (entry.id, entry.created);
            // A process that started within the period is counted from its beginning.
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

/// Keeps only programs that used a lot of something: the top 5 by CPU, 3 by memory and 2 by I/O, with overlaps counted once.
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
        // SAFETY: every out pointer is a live variable.
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.unwrap();
        let number = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        (number(idle), number(kernel) + number(user))
    }

    /// CPU usage measured in three different ways must be similar. Checks only ranges, so that it passes on any PC.
    #[test]
    fn cpu_agrees_across_sources() {
        // A virtual PC does not report its clock, and its load varies a lot.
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
