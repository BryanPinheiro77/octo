use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const EVENT: &str = "system-usage";
const EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CpuTicks {
    busy: u64,
    total: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Memory {
    total: u64,
    available: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SystemUsage {
    cpu: f64,
    memory: f64,
}

fn percent(part: u64, whole: u64) -> f64 {
    (part as f64 / whole as f64 * 100.0).clamp(0.0, 100.0)
}

fn cpu_percent(before: CpuTicks, after: CpuTicks) -> Option<f64> {
    let total = after.total.checked_sub(before.total)?;
    let busy = after.busy.checked_sub(before.busy)?;
    (total > 0).then(|| percent(busy.min(total), total))
}

fn memory_percent(memory: Memory) -> Option<f64> {
    (memory.total > 0).then(|| percent(memory.total.saturating_sub(memory.available), memory.total))
}

fn sample(before: Option<CpuTicks>, after: Option<CpuTicks>, memory: Option<Memory>) -> Option<SystemUsage> {
    let cpu = cpu_percent(before?, after?)?;
    let memory = memory_percent(memory?)?;
    Some(SystemUsage { cpu, memory })
}

pub fn on_launch(app: &AppHandle) {
    let Some(first) = platform::cpu_ticks() else {
        return;
    };
    let app = app.clone();
    let _ = thread::Builder::new().name("orkai-desktop-system".into()).spawn(move || {
        let mut before = Some(first);
        loop {
            thread::sleep(EVERY);
            let after = platform::cpu_ticks();
            if let Some(usage) = sample(before, after, platform::memory()) {
                let _ = app.emit(EVENT, usage);
            }
            before = after.or(before);
        }
    });
}

#[cfg(any(target_os = "linux", test))]
fn parse_proc_stat(text: &str) -> Option<CpuTicks> {
    const IDLE: usize = 3;
    const IOWAIT: usize = 4;
    const COUNTED: usize = 8;
    let line = text.lines().find(|line| line.starts_with("cpu "))?;
    let fields: Vec<u64> =
        line.split_whitespace().skip(1).take(COUNTED).map(str::parse).collect::<Result<_, _>>().ok()?;
    if fields.len() <= IOWAIT {
        return None;
    }
    let total: u64 = fields.iter().sum();
    let idle = fields[IDLE] + fields[IOWAIT];
    Some(CpuTicks { busy: total - idle, total })
}

#[cfg(any(target_os = "linux", test))]
fn parse_meminfo(text: &str) -> Option<Memory> {
    const KIB: u64 = 1024;
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
            .map(|kib| kib * KIB)
    };
    Some(Memory { total: field("MemTotal")?, available: field("MemAvailable")? })
}

#[cfg(windows)]
mod platform {
    use super::{CpuTicks, Memory};

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn ticks(&self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }

    pub fn cpu_ticks() -> Option<CpuTicks> {
        let (mut idle, mut kernel, mut user) = (FileTime::default(), FileTime::default(), FileTime::default());
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let total = kernel.ticks() + user.ticks();
        Some(CpuTicks { busy: total.saturating_sub(idle.ticks()), total })
    }

    pub fn memory() -> Option<Memory> {
        let mut status = MemoryStatusEx { length: size_of::<MemoryStatusEx>() as u32, ..MemoryStatusEx::default() };
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return None;
        }
        Some(Memory { total: status.total_phys, available: status.avail_phys })
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{CpuTicks, Memory, parse_meminfo, parse_proc_stat};

    pub fn cpu_ticks() -> Option<CpuTicks> {
        parse_proc_stat(&std::fs::read_to_string("/proc/stat").ok()?)
    }

    pub fn memory() -> Option<Memory> {
        parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{CStr, c_void};
    use std::sync::OnceLock;

    use super::{CpuTicks, Memory};

    type MachPort = u32;

    const KERN_SUCCESS: i32 = 0;
    const HOST_CPU_LOAD_INFO: i32 = 3;
    const HOST_VM_INFO64: i32 = 4;
    const CPU_STATE_IDLE: usize = 2;

    #[repr(C)]
    #[derive(Default)]
    struct CpuLoadInfo {
        ticks: [u32; 4],
    }

    #[repr(C)]
    #[derive(Default)]
    struct VmStatistics64 {
        free_count: u32,
        active_count: u32,
        inactive_count: u32,
        wire_count: u32,
        zero_fill_count: u64,
        reactivations: u64,
        pageins: u64,
        pageouts: u64,
        faults: u64,
        cow_faults: u64,
        lookups: u64,
        hits: u64,
        purges: u64,
        purgeable_count: u32,
        speculative_count: u32,
        decompressions: u64,
        compressions: u64,
        swapins: u64,
        swapouts: u64,
        compressor_page_count: u32,
        throttled_count: u32,
        external_page_count: u32,
        internal_page_count: u32,
        total_uncompressed_pages_in_compressor: u64,
    }

    unsafe extern "C" {
        fn mach_host_self() -> MachPort;
        fn host_statistics(host: MachPort, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
        fn host_statistics64(host: MachPort, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
        fn host_page_size(host: MachPort, size: *mut usize) -> i32;
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            old: *mut c_void,
            old_len: *mut usize,
            new: *mut c_void,
            new_len: usize,
        ) -> i32;
    }

    fn host() -> MachPort {
        static HOST: OnceLock<MachPort> = OnceLock::new();
        *HOST.get_or_init(|| unsafe { mach_host_self() })
    }

    fn words<T>() -> u32 {
        (size_of::<T>() / size_of::<i32>()) as u32
    }

    pub fn cpu_ticks() -> Option<CpuTicks> {
        let mut info = CpuLoadInfo::default();
        let mut count = words::<CpuLoadInfo>();
        let status =
            unsafe { host_statistics(host(), HOST_CPU_LOAD_INFO, (&raw mut info).cast::<i32>(), &raw mut count) };
        if status != KERN_SUCCESS {
            return None;
        }
        let total: u64 = info.ticks.iter().map(|&ticks| u64::from(ticks)).sum();
        Some(CpuTicks { busy: total - u64::from(info.ticks[CPU_STATE_IDLE]), total })
    }

    fn installed() -> Option<u64> {
        const NAME: &CStr = c"hw.memsize";
        let mut bytes = 0u64;
        let mut len = size_of::<u64>();
        let status =
            unsafe { sysctlbyname(NAME.as_ptr(), (&raw mut bytes).cast(), &raw mut len, std::ptr::null_mut(), 0) };
        (status == 0 && len == size_of::<u64>()).then_some(bytes)
    }

    pub fn memory() -> Option<Memory> {
        let total = installed()?;
        let mut page = 0usize;
        if unsafe { host_page_size(host(), &raw mut page) } != KERN_SUCCESS {
            return None;
        }
        let mut stats = VmStatistics64::default();
        let mut count = words::<VmStatistics64>();
        let status =
            unsafe { host_statistics64(host(), HOST_VM_INFO64, (&raw mut stats).cast::<i32>(), &raw mut count) };
        if status != KERN_SUCCESS {
            return None;
        }
        let app = u64::from(stats.internal_page_count.saturating_sub(stats.purgeable_count));
        let pages = app + u64::from(stats.wire_count) + u64::from(stats.compressor_page_count);
        let used = pages.saturating_mul(page as u64).min(total);
        Some(Memory { total, available: total - used })
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod platform {
    use super::{CpuTicks, Memory};

    pub fn cpu_ticks() -> Option<CpuTicks> {
        None
    }

    pub fn memory() -> Option<Memory> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cpu_is_the_busy_share_of_the_ticks_between_two_readings() {
        let before = CpuTicks { busy: 100, total: 1_000 };
        assert_eq!(cpu_percent(before, CpuTicks { busy: 350, total: 2_000 }), Some(25.0));
        assert_eq!(cpu_percent(before, CpuTicks { busy: 1_100, total: 2_000 }), Some(100.0));
        assert_eq!(cpu_percent(before, CpuTicks { busy: 100, total: 2_000 }), Some(0.0));
    }

    #[test]
    fn no_cpu_reading_without_ticks_in_between_or_with_counters_that_went_back() {
        let before = CpuTicks { busy: 100, total: 1_000 };
        assert_eq!(cpu_percent(before, before), None);
        assert_eq!(cpu_percent(before, CpuTicks { busy: 50, total: 2_000 }), None);
        assert_eq!(cpu_percent(before, CpuTicks { busy: 200, total: 900 }), None);
        assert_eq!(cpu_percent(before, CpuTicks { busy: 5_000, total: 2_000 }), Some(100.0), "never above 100%");
    }

    #[test]
    fn the_memory_is_what_is_not_available() {
        assert_eq!(memory_percent(Memory { total: 16, available: 4 }), Some(75.0));
        assert_eq!(memory_percent(Memory { total: 16, available: 16 }), Some(0.0));
        assert_eq!(memory_percent(Memory { total: 16, available: 32 }), Some(0.0));
        assert_eq!(memory_percent(Memory { total: 0, available: 0 }), None);
    }

    #[test]
    fn a_sample_needs_both_cpu_readings_and_the_memory() {
        let (before, after) = (CpuTicks { busy: 0, total: 0 }, CpuTicks { busy: 10, total: 40 });
        let memory = Memory { total: 8, available: 2 };
        assert_eq!(sample(Some(before), Some(after), Some(memory)), Some(SystemUsage { cpu: 25.0, memory: 75.0 }));
        assert_eq!(sample(None, Some(after), Some(memory)), None);
        assert_eq!(sample(Some(before), None, Some(memory)), None);
        assert_eq!(sample(Some(before), Some(after), None), None);
    }

    #[test]
    fn the_page_reads_the_sample_in_camel_case() {
        let json = serde_json::to_value(SystemUsage { cpu: 12.5, memory: 60.0 }).unwrap();
        assert_eq!(json, serde_json::json!({ "cpu": 12.5, "memory": 60.0 }));
    }

    #[test]
    fn linux_counts_idle_and_iowait_as_not_busy() {
        let stat = "cpu  100 20 30 800 50 0 0 0 7 0\ncpu0 50 10 15 400 25 0 0 0 0 0\n";
        assert_eq!(parse_proc_stat(stat), Some(CpuTicks { busy: 150, total: 1_000 }), "guest time is already in user");
        assert_eq!(parse_proc_stat("cpu0 1 2 3 4 5\n"), None);
        assert_eq!(parse_proc_stat("cpu  1 2 x 4 5\n"), None);
        assert_eq!(parse_proc_stat("cpu  1 2 3\n"), None);
    }

    #[test]
    fn linux_memory_is_total_against_available() {
        let meminfo = "MemTotal:       16000 kB\nMemFree:         1000 kB\nMemAvailable:    4000 kB\n";
        assert_eq!(parse_meminfo(meminfo), Some(Memory { total: 16_000 * 1024, available: 4_000 * 1024 }));
        assert_eq!(parse_meminfo("MemTotal: 16000 kB\n"), None);
    }

    #[test]
    fn this_computer_gives_a_reading() {
        if cfg!(not(any(windows, target_os = "linux", target_os = "macos"))) {
            return;
        }
        let before = platform::cpu_ticks().expect("cpu ticks");
        let memory = platform::memory().expect("memory");
        assert!(memory.total > 0 && memory.available <= memory.total, "{memory:?}");
        let mut spin = 0u64;
        let until = std::time::Instant::now() + Duration::from_millis(200);
        while std::time::Instant::now() < until {
            spin = spin.wrapping_add(1);
        }
        let after = platform::cpu_ticks().expect("cpu ticks");
        let usage = sample(Some(before), Some(after), Some(memory)).expect("sample");
        assert!((0.0..=100.0).contains(&usage.cpu) && usage.cpu > 0.0, "{usage:?} after {spin} spins");
        assert!((0.0..=100.0).contains(&usage.memory) && usage.memory > 0.0, "{usage:?}");
    }
}
