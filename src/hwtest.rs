// Hardware stress testing: load the CPU / RAM / disk while sampling
// temperatures, then compare the results against standard safe ranges.

use crate::i18n::t;
use crate::analyze::Severity;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use sysinfo::{Components, System};

/// A temperature benchmark range for one component, in °C.
#[derive(Clone, Debug, Serialize)]
pub struct TempBenchmark {
    pub component: String,
    pub idle_min: f32,
    pub idle_max: f32,
    pub load_min: f32,
    pub load_max: f32,
    pub warning: f32,
    pub critical: f32,
}

impl TempBenchmark {
    /// Classify a reading against the benchmark. `under_load` picks the load
    /// vs idle band.
    pub fn classify(&self, temp: f32, under_load: bool) -> TempStatus {
        if temp >= self.critical {
            return TempStatus::Critical;
        }
        if temp >= self.warning {
            return TempStatus::Warning;
        }
        if under_load {
            if temp >= self.load_max {
                return TempStatus::Hot;
            }
            if temp >= self.load_min {
                return TempStatus::Normal;
            }
            return TempStatus::Cool;
        }
        if temp >= self.idle_max {
            return TempStatus::Warm;
        }
        if temp >= self.idle_min {
            return TempStatus::Normal;
        }
        TempStatus::Cool
    }

    pub fn label(&self) -> String {
        match self.component.as_str() {
            "cpu" => t("پردازنده", "CPU").into(),
            "gpu" => t("کارت گرافیک", "GPU").into(),
            _ => self.component.clone(),
        }
    }
}

/// Standard safe temperature ranges (°C), based on typical desktop hardware
/// guidance. Values are conservative defaults; actual safe limits vary by
/// processor model and cooling solution.
pub fn standard_benchmarks() -> Vec<TempBenchmark> {
    vec![
        TempBenchmark {
            component: "cpu".into(),
            idle_min: 30.0,
            idle_max: 50.0,
            load_min: 60.0,
            load_max: 85.0,
            warning: 90.0,
            critical: 95.0,
        },
        TempBenchmark {
            component: "gpu".into(),
            idle_min: 30.0,
            idle_max: 55.0,
            load_min: 60.0,
            load_max: 85.0,
            warning: 90.0,
            critical: 95.0,
        },
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TempStatus {
    Cool,
    Normal,
    Warm,
    Hot,
    Warning,
    Critical,
}

impl TempStatus {
    pub fn label(self) -> &'static str {
        match self {
            TempStatus::Cool => t("سرد", "Cool"),
            TempStatus::Normal => t("عادی", "Normal"),
            TempStatus::Warm => t("داغ، قابل قبول", "Warm"),
            TempStatus::Hot => t("داغ است، نظارت کنید", "Hot"),
            TempStatus::Warning => t("هشدار: داغ است", "Warning: hot"),
            TempStatus::Critical => t("خطرناک: احتمال throttling", "Critical: throttling likely"),
        }
    }

    pub fn severity(self) -> Severity {
        match self {
            TempStatus::Critical => Severity::Critical,
            TempStatus::Warning => Severity::Critical,
            TempStatus::Hot => Severity::Warn,
            TempStatus::Warm => Severity::Info,
            TempStatus::Normal => Severity::Ok,
            TempStatus::Cool => Severity::Ok,
        }
    }

    pub fn color_key(self) -> &'static str {
        match self {
            TempStatus::Critical => "crit",
            TempStatus::Warning => "crit",
            TempStatus::Hot => "warn",
            TempStatus::Warm => "info",
            TempStatus::Normal => "ok",
            TempStatus::Cool => "ok",
        }
    }
}

/// Kind of stress test to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TestKind {
    Cpu,
    Ram,
    Disk,
    Full,
}

impl TestKind {
    pub fn label(self) -> &'static str {
        match self {
            TestKind::Cpu => t("استرس پردازنده", "CPU stress test"),
            TestKind::Ram => t("تست رم", "RAM test"),
            TestKind::Disk => t("تست دیسک", "Disk test"),
            TestKind::Full => t("تست کامل سخت‌افزار", "Full hardware test"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            TestKind::Cpu => t(
                "بار محاسباتی چند رشته‌ای بر روی پردازنده و سنجش دمای حداکثری.",
                "Multi-threaded compute load on the CPU, measuring peak temperature.",
            ),
            TestKind::Ram => t(
                "تخصیص و نوشتن در ~۵۱۲ میگابایت حافظه برای بررسی رم.",
                "Allocate and touch ~512 MiB of memory to exercise RAM.",
            ),
            TestKind::Disk => t(
                "نوشتن و خواندن یک فایل موقت برای بررسی سرعت دیسک.",
                "Write and read a temporary file to exercise disk I/O.",
            ),
            TestKind::Full => t(
                "تمام تست‌ها به ترتیب: پردازنده، رم و دیسک.",
                "All tests in sequence: CPU, RAM and disk.",
            ),
        }
    }
}

/// One temperature / load sample taken during a test.
#[derive(Clone, Debug, Serialize)]
pub struct TempSample {
    pub captured_at: String,
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub cpu_util: f32,
}

/// Result of a completed hardware test.
#[derive(Clone, Debug, Serialize)]
pub struct TestResult {
    pub id: i64,
    pub kind: TestKind,
    pub started_at: String,
    pub ended_at: String,
    pub duration_secs: f32,
    pub samples: Vec<TempSample>,
    pub max_cpu_temp: Option<f32>,
    pub avg_cpu_temp: Option<f32>,
    pub max_gpu_temp: Option<f32>,
    pub avg_gpu_temp: Option<f32>,
    pub max_cpu_util: f32,
    pub cpu_status: TempStatus,
    pub gpu_status: Option<TempStatus>,
    pub ram_ok: bool,
    pub ram_mbps: f32,
    pub disk_ok: bool,
    pub disk_write_mbps: f32,
    pub disk_read_mbps: f32,
    pub passed: bool,
}

/// Running state of a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TestState {
    Idle,
    Running,
    Completed,
    Cancelled,
    Error,
}

impl TestState {
    pub fn label(self) -> &'static str {
        match self {
            TestState::Idle => t("آماده", "Ready"),
            TestState::Running => t("در حال اجرا…", "Running…"),
            TestState::Completed => t("تکمیل شد", "Completed"),
            TestState::Cancelled => t("لغو شد", "Cancelled"),
            TestState::Error => t("خطا", "Error"),
        }
    }
}

/// Runs a blocking stress test. Intended to be called on a background thread;
/// results are delivered back to the UI through a channel.
pub fn run_test(kind: TestKind, duration_secs: u64, stop: Arc<AtomicBool>) -> TestResult {
    stop.store(true, Ordering::Relaxed);
    let start = Instant::now();
    let started_at = timestamp_now();

    let mut sys = System::new().expect("system info");
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    let mut comps = Components::new_with_refreshed_list()
        .unwrap_or_else(|_| Components::new().expect("components"));

    let mut samples: Vec<TempSample> = Vec::new();
    let mut max_cpu_temp: Option<f32> = None;
    let mut max_gpu_temp: Option<f32> = None;
    let mut max_cpu_util = 0.0f32;
    let mut ram_ok = false;
    let mut ram_mbps = 0.0f32;
    let mut disk_ok = false;
    let mut disk_write_mbps = 0.0f32;
    let mut disk_read_mbps = 0.0f32;

    let test_cpu = matches!(kind, TestKind::Cpu | TestKind::Full);
    let test_ram = matches!(kind, TestKind::Ram | TestKind::Full);
    let test_disk = matches!(kind, TestKind::Disk | TestKind::Full);

    // Kick off CPU load on all available threads (only for the CPU/full test).
    let deadline = start + Duration::from_secs(duration_secs);
    let mut cpu_threads: Vec<_> = Vec::new();
    if test_cpu {
        cpu_threads = (0..std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1))
            .map(|_| {
                let stop = stop.clone();
                let end = deadline;
                std::thread::spawn(move || cpu_stress(stop, end))
            })
            .collect();
    }

    // RAM load.
    let mut ram_handle: Option<std::thread::JoinHandle<(bool, f32)>> = None;
    if test_ram {
        let stop = stop.clone();
        ram_handle = Some(std::thread::spawn(move || ram_stress(stop)));
    }

    // Disk load.
    let mut disk_handle: Option<std::thread::JoinHandle<(bool, f32, f32)>> = None;
    if test_disk {
        let stop = stop.clone();
        disk_handle = Some(std::thread::spawn(move || disk_stress(stop)));
    }

    // Sample temperatures every 500 ms until the deadline or a stop request.
    while start.elapsed() < Duration::from_secs(duration_secs) && stop.load(Ordering::Relaxed) {
        sys.refresh_cpu_usage();
        comps.refresh(false);

        let cpu_temp = read_cpu_temp(&comps);
        let gpu_temp = read_gpu_temp(&comps);
        let cpu_util = sys.global_cpu_usage();

        max_cpu_util = max_cpu_util.max(cpu_util);
        if let Some(t) = cpu_temp {
            max_cpu_temp = Some(max_cpu_temp.unwrap_or(t).max(t));
        }
        if let Some(t) = gpu_temp {
            max_gpu_temp = Some(max_gpu_temp.unwrap_or(t).max(t));
        }

        samples.push(TempSample {
            captured_at: timestamp_now(),
            cpu_temp,
            gpu_temp,
            cpu_util,
        });

        std::thread::sleep(Duration::from_millis(500));
    }

    stop.store(false, Ordering::Relaxed);
    for t in cpu_threads {
        let _ = t.join();
    }
    if let Some(handle) = ram_handle && let Ok((ok, mbps)) = handle.join() {
        ram_ok = ok;
        ram_mbps = mbps;
    }
    if let Some(handle) = disk_handle && let Ok((ok, write_mbps, read_mbps)) = handle.join() {
        disk_ok = ok;
        disk_write_mbps = write_mbps;
        disk_read_mbps = read_mbps;
    }

    let ended_at = timestamp_now();
    let duration_secs = start.elapsed().as_secs_f32();

    let cpu_count = samples.iter().filter(|s| s.cpu_temp.is_some()).count();
    let gpu_count = samples.iter().filter(|s| s.gpu_temp.is_some()).count();

    let avg_cpu_temp = if cpu_count > 0 {
        Some(
            samples
                .iter()
                .filter_map(|s| s.cpu_temp)
                .sum::<f32>()
                / cpu_count as f32,
        )
    } else {
        None
    };
    let avg_gpu_temp = if gpu_count > 0 {
        Some(
            samples
                .iter()
                .filter_map(|s| s.gpu_temp)
                .sum::<f32>()
                / gpu_count as f32,
        )
    } else {
        None
    };

    let benchmarks = standard_benchmarks();
    let cpu_bench = benchmarks.iter().find(|b| b.component == "cpu");
    let gpu_bench = benchmarks.iter().find(|b| b.component == "gpu");

    let under_load = max_cpu_util > 50.0;
    let cpu_status = cpu_bench
        .map(|b| b.classify(max_cpu_temp.unwrap_or(0.0), under_load))
        .unwrap_or(TempStatus::Normal);
    let gpu_status = max_gpu_temp.map(|t| {
        gpu_bench
            .map(|b| b.classify(t, under_load))
            .unwrap_or(TempStatus::Normal)
    });

    let passed = (!test_cpu || cpu_status.severity() <= Severity::Warn)
        && gpu_status.is_none_or(|s| s.severity() <= Severity::Warn)
        && (!test_ram || ram_ok)
        && (!test_disk || disk_ok);

    TestResult {
        id: 0, // assigned by storage
        kind,
        started_at,
        ended_at,
        duration_secs,
        samples,
        max_cpu_temp: if cpu_count > 0 { max_cpu_temp } else { None },
        avg_cpu_temp,
        max_gpu_temp,
        avg_gpu_temp,
        max_cpu_util,
        cpu_status,
        gpu_status,
        ram_ok,
        ram_mbps,
        disk_ok,
        disk_write_mbps,
        disk_read_mbps,
        passed,
    }
}

/// Tell an in-progress test to stop as soon as possible.
pub fn request_stop(stop: &Arc<AtomicBool>) {
    stop.store(false, Ordering::Relaxed);
}

fn cpu_stress(stop: Arc<AtomicBool>, end: Instant) {
    // Compute-intensive mixing loop; black_box prevents optimisation away.
    let mut x: u64 = 0;
    while Instant::now() < end && stop.load(Ordering::Relaxed) {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        x ^= x >> 17;
        x = x.wrapping_mul(0xff51afd7ed558ccd);
        x ^= x >> 31;
        std::hint::black_box(x);
    }
}

fn ram_stress(stop: Arc<AtomicBool>) -> (bool, f32) {
    // Allocate and touch ~512 MiB to pressure RAM; report effective bandwidth.
    let size = 512 * 1024 * 1024;
    let mut buf = vec![0u8; size];
    let mut i = 0usize;
    let mut touched: u64 = 0;
    let start = Instant::now();
    while stop.load(Ordering::Relaxed) {
        buf[i] = buf[i].wrapping_add(1);
        touched += 4096;
        i = (i.wrapping_add(4096)) % size;
    }
    let elapsed = start.elapsed().as_secs_f32();
    let mbps = if elapsed > 0.0 {
        touched as f32 / elapsed / 1_000_000.0
    } else {
        0.0
    };
    std::hint::black_box(&buf);
    drop(buf);
    (true, mbps)
}

fn disk_stress(stop: Arc<AtomicBool>) -> (bool, f32, f32) {
    // Write and read a temporary file to exercise disk I/O; report throughput.
    let path = std::env::temp_dir().join("gologah-hwtest-disk.bin");
    let data = vec![0xAu8; 64 * 1024 * 1024]; // 64 MiB
    let mut write_mbps = 0.0f32;
    let mut read_mbps = 0.0f32;
    let mut ok = false;
    if stop.load(Ordering::Relaxed) && let Ok(mut f) = std::fs::File::create(&path) {
            let write_start = Instant::now();
            let _ = std::io::Write::write_all(&mut f, &data);
            let elapsed = write_start.elapsed().as_secs_f32();
            if elapsed > 0.0 {
                write_mbps = data.len() as f32 / elapsed / 1_000_000.0;
            }
            ok = true;
    }
    if stop.load(Ordering::Relaxed) && ok && let Ok(mut f) = std::fs::File::open(&path) {
            let read_start = Instant::now();
            let _ = std::io::copy(&mut f, &mut std::io::sink());
            let elapsed = read_start.elapsed().as_secs_f32();
            if elapsed > 0.0 {
                read_mbps = data.len() as f32 / elapsed / 1_000_000.0;
            }
    }
    let _ = std::fs::remove_file(&path);
    (ok, write_mbps, read_mbps)
}

fn read_cpu_temp(comps: &Components) -> Option<f32> {
    comps
        .iter()
        .filter(|c| {
            let l = c.label().to_lowercase();
            ["cpu", "package", "tctl", "tdie", "core"]
                .iter()
                .any(|k| l.contains(k))
        })
        .filter_map(|c| c.temperature())
        .filter(|t| t.is_finite() && *t > 0.0)
        .fold(None, |acc, t| Some(acc.map_or(t, |a| a.max(t))))
}

fn read_gpu_temp(comps: &Components) -> Option<f32> {
    comps
        .iter()
        .filter(|c| {
            let l = c.label().to_lowercase();
            ["gpu", "graphics", "edge", "junction", "hotspot"]
                .iter()
                .any(|k| l.contains(k))
        })
        .filter_map(|c| c.temperature())
        .filter(|t| t.is_finite() && *t > 0.0)
        .fold(None, |acc, t| Some(acc.map_or(t, |a| a.max(t))))
}

fn timestamp_now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_cpu_temperatures() {
        let b = TempBenchmark {
            component: "cpu".into(),
            idle_min: 30.0,
            idle_max: 50.0,
            load_min: 60.0,
            load_max: 85.0,
            warning: 90.0,
            critical: 95.0,
        };
        assert_eq!(b.classify(40.0, false), TempStatus::Normal);
        assert_eq!(b.classify(55.0, false), TempStatus::Warm);
        assert_eq!(b.classify(70.0, true), TempStatus::Normal);
        assert_eq!(b.classify(88.0, true), TempStatus::Hot);
        assert_eq!(b.classify(91.0, true), TempStatus::Warning);
        assert_eq!(b.classify(97.0, true), TempStatus::Critical);
    }

    #[test]
    fn passed_requires_warn_or_better() {
        let b = TempBenchmark {
            component: "cpu".into(),
            idle_min: 30.0,
            idle_max: 50.0,
            load_min: 60.0,
            load_max: 85.0,
            warning: 90.0,
            critical: 95.0,
        };
        assert!(b.classify(80.0, true).severity() <= Severity::Warn);
        assert!(b.classify(91.0, true).severity() > Severity::Warn);
    }
}
