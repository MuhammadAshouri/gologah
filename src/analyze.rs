// Static bottleneck analysis: what will hold this machine back, based on
// its parts alone (no load needed).

use crate::db::{CPU_REF, GPU_REF};
use crate::hw::SystemInfo;
use crate::i18n::{t, ts};
use crate::tf;
use serde::Serialize;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Ok,
    Info,
    Warn,
    Critical,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Cpu,
    Gpu,
    Ram,
    Vram,
    Storage,
    Balance,
}

impl Component {
    pub fn label(self) -> &'static str {
        match self {
            Component::Cpu => t("پردازنده", "CPU"),
            Component::Gpu => t("کارت گرافیک", "GPU"),
            Component::Ram => t("رم", "RAM"),
            Component::Vram => t("حافظه گرافیک", "VRAM"),
            Component::Storage => t("ذخیره‌سازی", "Storage"),
            Component::Balance => t("توازن CPU/GPU", "CPU/GPU balance"),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct Finding {
    pub severity: Severity,
    pub component: Component,
    pub title: String,
    pub advice: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Analysis {
    /// CPU and GPU on a common 0–100 scale (100 ≈ Ryzen 7 9800X3D / RTX 4090).
    pub cpu_index: f32,
    pub gpu_index: Option<f32>,
    /// Expected graphics preset for modern AAA games at 1080p.
    pub tier: String,
    pub findings: Vec<Finding>,
}

fn f(severity: Severity, component: Component, title: String, advice: String) -> Finding {
    Finding {
        severity,
        component,
        title,
        advice,
    }
}

pub fn analyze(s: &SystemInfo) -> Analysis {
    use Component::*;
    use Severity::*;
    let mut out = Vec::new();

    let cpu_index = s.cpu.score as f32 / CPU_REF * 100.0;
    let gpu = s.primary_gpu();
    let gpu_index = gpu
        .and_then(|g| g.score)
        .map(|v| v as f32 / GPU_REF * 100.0);

    if s.cpu.matched.is_none() {
        out.push(f(
            Info,
            Cpu,
            tf!("مدل پردازنده «{}» در پایگاه‌داده نیست؛ امتیاز آن از روی فرکانس و تعداد هسته تخمین زده شد.",
                "CPU \"{}\" is not in the database; its score was estimated from clock speed and core count.", s.cpu.brand),
            ts("برای دقت بیشتر، مدل را در «تنظیمات ← شناسایی سخت‌افزار» وارد کنید (مثلاً i5-12400).".into(), "For a precise score, enter the model under Settings → Hardware detection (for example i5-12400).".into()),
        ));
    }

    // CPU/GPU balance
    match (gpu, gpu_index) {
        (None, _) => out.push(f(
            Warn,
            Gpu,
            t("هیچ کارت گرافیکی شناسایی نشد.", "No GPU was detected.").into(),
            t(
                "درایور گرافیک را نصب کنید یا مدل را در «تنظیمات ← شناسایی سخت‌افزار» وارد کنید (مثلاً RTX 3060).",
                "Install the graphics driver or enter the model under Settings → Hardware detection (for example RTX 3060).",
            )
            .into(),
        )),
        (Some(g), None) => out.push(f(
            Warn,
            Gpu,
            tf!(
                "مدل کارت گرافیک «{}» در پایگاه‌داده نیست؛ مقایسه با بازی‌ها ممکن نیست.",
                "GPU \"{}\" is not in the database; game comparisons are unavailable.",
                g.name
            ),
            t(
                "نام دقیق مدل را در «تنظیمات ← شناسایی سخت‌افزار» وارد کنید (مثلاً RTX 3060).",
                "Enter the exact model under Settings → Hardware detection (for example RTX 3060).",
            )
            .into(),
        )),
        (Some(_), Some(gi)) => {
            let ratio = gi / cpu_index.max(1.0);
            if ratio > 1.6 {
                out.push(f(
                    if ratio > 2.2 { Critical } else { Warn },
                    Balance,
                    tf!("پردازنده گلوگاه کارت گرافیک است (نسبت GPU به CPU ≈ {:.1}). در رزولوشن 1080p بخشی از توان گرافیک هدر می‌رود.",
                        "The CPU bottlenecks the GPU (GPU/CPU ratio ≈ {:.1}). At 1080p part of the GPU's power is wasted.", ratio),
                    t("رزولوشن یا تنظیمات گرافیکی را بالا ببرید (1440p/4K) تا بار به GPU منتقل شود، یا پردازنده را ارتقا دهید.",
                      "Raise resolution/graphics settings (1440p/4K) to shift load to the GPU, or upgrade the CPU.").into(),
                ));
            } else if ratio < 0.45 {
                out.push(f(
                    if ratio < 0.3 { Critical } else { Warn },
                    Balance,
                    tf!("کارت گرافیک حلقه ضعیف سیستم است (نسبت GPU به CPU ≈ {:.2}). پردازنده خیلی قوی‌تر از گرافیک است.",
                        "The GPU is the weak link (GPU/CPU ratio ≈ {:.2}). The CPU is far stronger than the graphics card.", ratio),
                    t("ارتقای کارت گرافیک بیشترین تأثیر را روی FPS دارد. تا آن موقع از DLSS/FSR و تنظیمات پایین‌تر استفاده کنید.",
                      "A GPU upgrade gives the biggest FPS gain. Until then use DLSS/FSR and lower settings.").into(),
                ));
            } else {
                out.push(f(
                    Ok,
                    Balance,
                    tf!(
                        "پردازنده و کارت گرافیک هم‌تراز هستند (نسبت ≈ {:.2}).",
                        "CPU and GPU are well matched (ratio ≈ {:.2}).",
                        ratio
                    ),
                    String::new(),
                ));
            }
        }
    }

    if let Some(g) = gpu
        && g.integrated
        && s.gpus.iter().all(|x| x.integrated)
    {
        out.push(f(
                Critical,
                Gpu,
                tf!("فقط گرافیک مجتمع ({}) وجود دارد؛ بازی‌های سنگین روی این سیستم اجرا نمی‌شوند یا بسیار کند هستند.",
                    "Only integrated graphics ({}) present; demanding games will not run or will run very poorly.", g.name),
                t("برای بازی، کارت گرافیک مجزا لازم است.", "A discrete graphics card is required for gaming.").into(),
            ));
    }

    // VRAM
    if let Some(vram) = gpu.and_then(|g| if g.integrated { None } else { g.vram_bytes }) {
        let gb = crate::hw::gib(vram);
        let (sev, title) = if gb < 3.5 {
            (
                Critical,
                tf!(
                    "حافظه گرافیک {:.0} گیگابایت است؛ بسیاری از بازی‌های جدید حداقل ۶ گیگ می‌خواهند.",
                    "Only {:.0} GB VRAM; many new games require at least 6 GB.",
                    gb
                ),
            )
        } else if gb < 5.5 {
            (
                Warn,
                tf!(
                    "حافظه گرافیک {:.0} گیگابایت است؛ در بازی‌های جدید کیفیت بافت‌ها را باید پایین آورد.",
                    "{:.0} GB VRAM; texture quality must be lowered in new games.",
                    gb
                ),
            )
        } else if gb < 7.5 {
            (
                Info,
                tf!(
                    "حافظه گرافیک {:.0} گیگابایت است؛ برای 1080p کافی است اما بافت‌های Ultra ممکن است لگ ایجاد کنند.",
                    "{:.0} GB VRAM; fine for 1080p but Ultra textures may stutter.",
                    gb
                ),
            )
        } else {
            (
                Ok,
                tf!(
                    "حافظه گرافیک {:.0} گیگابایت — کافی.",
                    "{:.0} GB VRAM — sufficient.",
                    gb
                ),
            )
        };
        out.push(f(
            sev,
            Vram,
            title,
            if sev >= Warn {
                t(
                    "کیفیت Textures را یک یا دو پله پایین بیاورید.",
                    "Drop Texture quality by one or two steps.",
                )
                .into()
            } else {
                String::new()
            },
        ));
    }

    // CPU cores
    let cores = s.cpu.physical_cores;
    if cores < 4 {
        out.push(f(
            Critical,
            Cpu,
            tf!(
                "پردازنده فقط {} هسته فیزیکی دارد.",
                "The CPU has only {} physical cores.",
                cores
            ),
            t(
                "بازی‌های امروزی حداقل ۴ و ترجیحاً ۶ هسته می‌خواهند.",
                "Modern games need at least 4, ideally 6 cores.",
            )
            .into(),
        ));
    } else if cores < 6 {
        out.push(f(
            Warn,
            Cpu,
            tf!(
                "پردازنده {} هسته فیزیکی دارد؛ در بازی‌های جهان‌باز ممکن است افت فریم و لگ ببینید.",
                "{} physical cores; open-world games may stutter.",
                cores
            ),
            t(
                "برنامه‌های پس‌زمینه (مرورگر، دیسکورد) را هنگام بازی ببندید.",
                "Close background apps (browser, Discord) while gaming.",
            )
            .into(),
        ));
    }

    // RAM
    let ram = s.ram_gb();
    let ram_r = ram.round();
    if ram < 7.5 {
        out.push(f(
            Critical,
            Ram,
            tf!(
                "رم سیستم {} گیگابایت است؛ زیر حداقل اکثر بازی‌ها.",
                "{} GB RAM; below most games' minimum.",
                ram_r
            ),
            t(
                "حداقل به ۱۶ گیگابایت (دوکاناله) ارتقا دهید.",
                "Upgrade to at least 16 GB (dual channel).",
            )
            .into(),
        ));
    } else if ram < 15.0 {
        out.push(f(
            Warn,
            Ram,
            tf!(
                "رم سیستم {} گیگابایت است؛ بازی‌های جدید ۱۶ گیگ پیشنهاد می‌کنند.",
                "{} GB RAM; new games recommend 16 GB.",
                ram_r
            ),
            t(
                "ارتقا به ۱۶ گیگابایت دوکاناله لگ‌ها را کم می‌کند.",
                "Upgrading to 16 GB dual-channel reduces stutter.",
            )
            .into(),
        ));
    } else {
        out.push(f(
            Ok,
            Ram,
            tf!(
                "رم سیستم {} گیگابایت — کافی.",
                "{} GB RAM — sufficient.",
                ram_r
            ),
            String::new(),
        ));
    }
    if s.swap_bytes == 0 && ram < 15.0 {
        out.push(f(
            Warn,
            Ram,
            t(
                "حافظه مجازی (Swap/Pagefile) غیرفعال است.",
                "Swap/pagefile is disabled.",
            )
            .into(),
            t(
                "با رم کم، نبودِ حافظه مجازی باعث کرش بازی می‌شود؛ آن را فعال کنید.",
                "With little RAM this causes crashes; enable it.",
            )
            .into(),
        ));
    }

    // Storage
    for d in &s.disks {
        if d.kind == "HDD" {
            out.push(f(
                if d.is_system { Warn } else { Info },
                Storage,
                tf!(
                    "درایو {} هارد مکانیکی (HDD) است.",
                    "Drive {} is a mechanical hard disk (HDD).",
                    crate::i18n::ltr(&d.mount)
                ),
                t(
                    "بازی‌ها روی HDD زمان لود طولانی و استاتر دارند؛ بازی‌ها را روی SSD نصب کنید.",
                    "Games on an HDD load slowly and stutter; install them on an SSD.",
                )
                .into(),
            ));
        }
        let free_pct = d.available_bytes as f64 / d.total_bytes.max(1) as f64 * 100.0;
        if free_pct < 10.0 {
            out.push(f(
                if free_pct < 5.0 { Critical } else { Warn },
                Storage,
                tf!(
                    "فضای خالی درایو {} فقط {:.0}٪ است.",
                    "Drive {} has only {:.0}% free space.",
                    crate::i18n::ltr(&d.mount),
                    free_pct
                ),
                t(
                    "دیسک پر سرعت نوشتن را کم می‌کند و جایی برای آپدیت بازی‌ها نمی‌گذارد.",
                    "A full disk slows writes and leaves no room for game updates.",
                )
                .into(),
            ));
        }
    }

    out.sort_by_key(|x| std::cmp::Reverse(x.severity));
    Analysis {
        cpu_index,
        gpu_index,
        tier: tier_name(gpu_index, cpu_index).into(),
        findings: out,
    }
}

// Expected preset for current AAA games at 1080p, limited by the weaker of
// CPU and GPU.
fn tier_name(gpu_index: Option<f32>, cpu_index: f32) -> &'static str {
    let Some(gi) = gpu_index else {
        return t("نامشخص", "Unknown");
    };
    let eff = gi.min(cpu_index * 1.1);
    if eff < 8.0 {
        t("خیلی ضعیف (فقط بازی‌های سبک)", "Very low (light games only)")
    } else if eff < 18.0 {
        t("پایین (Low)", "Low")
    } else if eff < 32.0 {
        t("متوسط (Medium)", "Medium")
    } else if eff < 55.0 {
        t("بالا (High)", "High")
    } else {
        t("خیلی بالا (Ultra)", "Ultra")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::{CpuInfo, DiskInfo, GpuInfo};

    const GIB: u64 = 1 << 30;

    fn gpu(score: Option<u32>, vram_gib: u64, integrated: bool) -> GpuInfo {
        GpuInfo {
            identity: "gpu:test".into(),
            name: "Test GPU".into(),
            vendor: "Test".into(),
            vram_bytes: Some(vram_gib * GIB),
            score,
            matched: score.map(|_| "test gpu".into()),
            integrated,
        }
    }

    fn disk(kind: &str, is_system: bool, free_pct: u64) -> DiskInfo {
        DiskInfo {
            mount: if is_system {
                "/".into()
            } else {
                "/mnt/games".into()
            },
            name: "disk".into(),
            kind: kind.into(),
            total_bytes: 100 * GIB,
            available_bytes: free_pct * GIB,
            is_system,
        }
    }

    // A balanced machine with nothing wrong: CPU and GPU both at index 100.
    fn healthy() -> SystemInfo {
        SystemInfo {
            os: "Test OS".into(),
            cpu: CpuInfo {
                brand: "Test CPU".into(),
                physical_cores: 8,
                logical_cores: 16,
                max_ghz: 4.5,
                score: CPU_REF as u32,
                matched: Some("test cpu".into()),
            },
            ram_bytes: 32 * GIB,
            swap_bytes: 8 * GIB,
            gpus: vec![gpu(Some(GPU_REF as u32), 12, false)],
            disks: vec![disk("SSD", true, 50)],
        }
    }

    fn has(a: &Analysis, severity: Severity, component: Component) -> bool {
        a.findings
            .iter()
            .any(|x| x.severity == severity && x.component == component)
    }

    fn count(a: &Analysis, component: Component) -> usize {
        a.findings
            .iter()
            .filter(|x| x.component == component)
            .count()
    }

    #[test]
    fn healthy_machine_reports_no_problems() {
        let a = analyze(&healthy());
        assert!((a.cpu_index - 100.0).abs() < 0.01);
        assert_eq!(a.gpu_index.map(f32::round), Some(100.0));
        assert!(has(&a, Severity::Ok, Component::Balance));
        assert!(
            a.findings.iter().all(|x| x.severity == Severity::Ok),
            "{:?}",
            a.findings
        );
    }

    #[test]
    fn slow_cpu_bottlenecks_the_gpu() {
        let mut s = healthy();
        s.cpu.score = 120; // CPU index ≈ 55.8, GPU/CPU ratio ≈ 1.8
        assert!(has(&analyze(&s), Severity::Warn, Component::Balance));
        s.cpu.score = 86; // CPU index 40, ratio 2.5
        assert!(has(&analyze(&s), Severity::Critical, Component::Balance));
    }

    #[test]
    fn weak_gpu_is_the_weak_link() {
        let mut s = healthy();
        s.gpus = vec![gpu(Some(14_400), 12, false)]; // GPU index 40, ratio 0.4
        assert!(has(&analyze(&s), Severity::Warn, Component::Balance));
        s.gpus = vec![gpu(Some(7_200), 12, false)]; // GPU index 20, ratio 0.2
        assert!(has(&analyze(&s), Severity::Critical, Component::Balance));
    }

    #[test]
    fn missing_or_unknown_gpu_warns_and_skips_the_balance_check() {
        let mut s = healthy();
        s.gpus.clear();
        let a = analyze(&s);
        assert!(has(&a, Severity::Warn, Component::Gpu));
        assert_eq!(count(&a, Component::Balance), 0);
        assert_eq!(count(&a, Component::Vram), 0);
        assert!(a.gpu_index.is_none());

        s.gpus = vec![gpu(None, 8, false)]; // detected, but not in the database
        let a = analyze(&s);
        assert!(has(&a, Severity::Warn, Component::Gpu));
        assert_eq!(count(&a, Component::Balance), 0);
        assert!(a.gpu_index.is_none());
    }

    #[test]
    fn only_integrated_graphics_is_critical_and_skips_vram() {
        let mut s = healthy();
        s.gpus = vec![gpu(Some(3_000), 2, true)];
        let a = analyze(&s);
        assert!(has(&a, Severity::Critical, Component::Gpu));
        assert_eq!(count(&a, Component::Vram), 0);

        // A discrete card next to the iGPU becomes the primary GPU.
        s.gpus.push(gpu(Some(GPU_REF as u32), 12, false));
        let a = analyze(&s);
        assert!(!has(&a, Severity::Critical, Component::Gpu));
        assert!(has(&a, Severity::Ok, Component::Vram));
    }

    #[test]
    fn vram_thresholds() {
        for (vram_gib, expected) in [
            (2, Severity::Critical),
            (4, Severity::Warn),
            (6, Severity::Info),
            (8, Severity::Ok),
        ] {
            let mut s = healthy();
            s.gpus = vec![gpu(Some(GPU_REF as u32), vram_gib, false)];
            let a = analyze(&s);
            assert!(
                has(&a, expected, Component::Vram),
                "{vram_gib} GiB: {:?}",
                a.findings
            );
            assert_eq!(count(&a, Component::Vram), 1);
        }
    }

    #[test]
    fn core_count_thresholds() {
        let mut s = healthy();
        s.cpu.physical_cores = 2;
        assert!(has(&analyze(&s), Severity::Critical, Component::Cpu));
        s.cpu.physical_cores = 4;
        assert!(has(&analyze(&s), Severity::Warn, Component::Cpu));
        s.cpu.physical_cores = 6;
        assert_eq!(count(&analyze(&s), Component::Cpu), 0);
    }

    #[test]
    fn ram_thresholds_and_missing_swap() {
        let mut s = healthy();
        s.ram_bytes = 4 * GIB;
        assert!(has(&analyze(&s), Severity::Critical, Component::Ram));
        s.ram_bytes = 8 * GIB;
        assert!(has(&analyze(&s), Severity::Warn, Component::Ram));
        s.ram_bytes = 16 * GIB;
        assert!(has(&analyze(&s), Severity::Ok, Component::Ram));

        // No swap only matters when RAM is short.
        s.swap_bytes = 0;
        assert_eq!(count(&analyze(&s), Component::Ram), 1);
        s.ram_bytes = 8 * GIB;
        let a = analyze(&s);
        let ram_warnings = a
            .findings
            .iter()
            .filter(|x| x.component == Component::Ram && x.severity == Severity::Warn)
            .count();
        assert_eq!(
            ram_warnings, 2,
            "low RAM and disabled swap: {:?}",
            a.findings
        );
    }

    #[test]
    fn storage_checks() {
        let mut s = healthy();
        s.disks = vec![disk("HDD", true, 50)];
        assert!(has(&analyze(&s), Severity::Warn, Component::Storage));

        s.disks = vec![disk("SSD", true, 50), disk("HDD", false, 50)];
        let a = analyze(&s);
        assert!(has(&a, Severity::Info, Component::Storage));
        assert!(!has(&a, Severity::Warn, Component::Storage));

        s.disks = vec![disk("SSD", true, 8)];
        assert!(has(&analyze(&s), Severity::Warn, Component::Storage));
        s.disks = vec![disk("SSD", true, 4)];
        assert!(has(&analyze(&s), Severity::Critical, Component::Storage));
    }

    #[test]
    fn unknown_cpu_is_flagged_as_an_estimate() {
        let mut s = healthy();
        s.cpu.matched = None;
        assert!(has(&analyze(&s), Severity::Info, Component::Cpu));
    }

    #[test]
    fn findings_are_ordered_most_severe_first() {
        let mut s = healthy();
        s.cpu.matched = None; // Info, pushed first
        s.cpu.physical_cores = 4; // Warn
        s.ram_bytes = 4 * GIB; // Critical
        s.disks = vec![disk("SSD", true, 50), disk("HDD", false, 50)]; // Info
        let a = analyze(&s);
        assert!(a.findings.len() >= 4);
        assert_eq!(a.findings[0].severity, Severity::Critical);
        assert!(
            a.findings
                .windows(2)
                .all(|w| w[0].severity >= w[1].severity),
            "{:?}",
            a.findings
        );
    }

    #[test]
    fn tier_is_limited_by_the_weaker_part() {
        // Compared with each other, not with text, so the UI language doesn't matter.
        assert_eq!(tier_name(Some(100.0), 10.0), tier_name(Some(10.0), 100.0));
        assert_ne!(tier_name(Some(100.0), 100.0), tier_name(Some(10.0), 100.0));
        assert_ne!(tier_name(None, 100.0), tier_name(Some(100.0), 100.0));
    }
}
