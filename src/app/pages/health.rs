// "Health" page: precise static health assessment for RAM, HDD and SSD,
// shown in a grid. No live stress tests.
use super::{page, scroller};
use crate::style::{H2, Pal, SMALL, SMALL_STRONG, card, label_value, meter, pill};
use crate::{State, empty_note};
use gologah::hw::gib;
use gologah::i18n::t;
use rune::{Color, El, col, icon, row, spacer, text};

/// Icon definitions for each component, tinted by `.color()`.
static RAM_ICON: rune::Icon = rune::Icon {
    name: "health-ram",
    view: 16.0,
    body: r#"<rect x="2" y="4" width="12" height="8" rx="1" fill="none" stroke="currentColor" stroke-width="1.5"/><rect x="3" y="5.5" width="4" height="2" fill="currentColor"/><rect x="8" y="5.5" width="5" height="2" fill="currentColor"/><rect x="3" y="8.5" width="10" height="2" fill="none" stroke="currentColor" stroke-width="1"/>"#,
};
static HDD_ICON: rune::Icon = rune::Icon {
    name: "health-hdd",
    view: 16.0,
    body: r#"<rect x="2" y="4" width="12" height="8" rx="1" fill="none" stroke="currentColor" stroke-width="1.5"/><circle cx="5" cy="8" r="1.5" fill="currentColor"/><circle cx="8" cy="8" r="1.5" fill="currentColor"/><circle cx="11" cy="8" r="1.5" fill="currentColor"/><path d="M2 12h12" stroke="currentColor" stroke-width="1" stroke-linecap="round"/>"#,
};
static SSD_ICON: rune::Icon = rune::Icon {
    name: "health-ssd",
    view: 16.0,
    body: r#"<rect x="2" y="4" width="12" height="8" rx="1" fill="none" stroke="currentColor" stroke-width="1.5"/><rect x="4" y="6" width="8" height="4" rx="0.5" fill="currentColor"/><rect x="4" y="10" width="8" height="2" fill="none" stroke="currentColor" stroke-width="1"/>"#,
};

/// Health level of a component, computed precisely from its readings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Health {
    Healthy,
    Good,
    Warning,
    Critical,
}

impl Health {
    /// From disk free-space percentage.
    fn from_disk_free(free_pct: f32) -> Self {
        if free_pct >= 80.0 {
            Health::Healthy
        } else if free_pct >= 50.0 {
            Health::Good
        } else if free_pct >= 20.0 {
            Health::Warning
        } else {
            Health::Critical
        }
    }

    /// From RAM usage percentage.
    fn from_ram_usage(usage_pct: f32) -> Self {
        if usage_pct < 50.0 {
            Health::Healthy
        } else if usage_pct < 75.0 {
            Health::Good
        } else if usage_pct < 90.0 {
            Health::Warning
        } else {
            Health::Critical
        }
    }

    fn label(self) -> &'static str {
        match self {
            Health::Healthy => t("سالم", "Healthy"),
            Health::Good => t("خوب", "Good"),
            Health::Warning => t("هشدار", "Warning"),
            Health::Critical => t("بحرانی", "Critical"),
        }
    }

    fn color(self, p: &Pal) -> Color {
        match self {
            Health::Healthy => p.ok,
            Health::Good => p.info,
            Health::Warning => p.warn,
            Health::Critical => p.crit,
        }
    }

    fn advice(self) -> &'static str {
        match self {
            Health::Healthy => t("بدون مشکل.", "No issues."),
            Health::Good => t(
                "وضعیت خوب است، نظارت کنید.",
                "Good condition; keep monitoring.",
            ),
            Health::Warning => t(
                "به زودی ممکن است مشکل ایجاد کند.",
                "May start causing issues soon.",
            ),
            Health::Critical => t("نیاز به اقدام فوری دارد.", "Needs immediate attention."),
        }
    }
}

pub fn view(s: &State, p: &Pal) -> El {
    let Some(sys) = &s.sys else {
        return empty_note(
            p,
            t(
                "هنوز سخت‌افزار شناسایی نشده است",
                "Hardware detection hasn't finished",
            ),
        );
    };

    let ram_total = sys.ram_bytes;
    let ram_used = s.health_mem_used;
    let ram_free = ram_total.saturating_sub(ram_used);
    let ram_pct = if ram_total > 0 {
        ram_used as f32 / ram_total as f32 * 100.0
    } else {
        0.0
    };
    let ram_health = Health::from_ram_usage(ram_pct.clamp(0.0, 100.0));

    let intro = col()
        .w_full()
        .gap(4.0)
        .child(text(t("بررسی سلامت سخت‌افزار", "Hardware health check")).font(H2).color(p.text))
        .child(
            text(t(
                "وضعیت رم، هارد دیسک و اس اس دی را بر اساس میزان استفاده و فضای خالی ارزیابی می‌کند.",
                "Assesses RAM, HDD and SSD health based on usage and free space.",
            ))
            .font(SMALL)
            .color(p.muted)
            .wrap(),
        );

    // Grid of component health cards: RAM, HDD, SSD.
    let grid = row()
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .child(ram_card(
            p, ram_total, ram_used, ram_free, ram_pct, ram_health,
        ))
        .child(hdd_card(sys, p))
        .child(ssd_card(sys, p));
    scroller(
        "health-scroll",
        page("health-page").child(intro).child(grid),
    )
}

fn component_card(
    p: &Pal,
    icon_def: &'static rune::Icon,
    label: &str,
    health: Health,
    body: El,
) -> El {
    card(p)
        .padding(16.0)
        .gap(10.0)
        .w_full()
        .grow(1.0)
        .min_w(240.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(icon(icon_def, 20.0).color(health.color(p)))
                .child(spacer())
                .child(pill(health.label(), health.color(p)).key("health-pill")),
        )
        .child(text(label).font(SMALL_STRONG).color(p.text))
        .child(body)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text(health.advice()).font(SMALL).color(p.muted).wrap())
                .child(spacer()),
        )
}

fn ram_card(p: &Pal, total: u64, used: u64, free: u64, pct: f32, health: Health) -> El {
    let body = col()
        .w_full()
        .gap(6.0)
        .child(label_value(
            p,
            t("کل", "Total"),
            format!("{:.0} GB", gib(total)),
        ))
        .child(label_value(
            p,
            t("در حال استفاده", "Used"),
            format!("{:.0} GB", gib(used)),
        ))
        .child(label_value(
            p,
            t("خالی", "Free"),
            format!("{:.0} GB", gib(free)),
        ))
        .child(label_value(p, t("استفاده", "Usage"), format!("{pct:.0}%")))
        .child(meter(p, pct.clamp(0.0, 100.0), health.color(p)));
    component_card(p, &RAM_ICON, t("رم", "RAM"), health, body)
}

fn disk_card(
    p: &Pal,
    icon: &'static rune::Icon,
    label: &str,
    d: &gologah::hw::DiskInfo,
    health: Health,
) -> El {
    let free_pct = d.available_bytes as f64 / d.total_bytes.max(1) as f64 * 100.0;
    let body = col()
        .w_full()
        .gap(6.0)
        .child(label_value(p, t("نقطه اتصال", "Mount"), d.mount.clone()))
        .child(label_value(
            p,
            t("حجم کل", "Total"),
            format!("{:.0} GB", gib(d.total_bytes)),
        ))
        .child(label_value(
            p,
            t("خالی", "Free"),
            format!("{:.0} GB", gib(d.available_bytes)),
        ))
        .child(label_value(
            p,
            t("percent_free", "percent_free"),
            format!("{free_pct:.0}%"),
        ))
        .child(meter(p, free_pct.clamp(0.0, 100.0) as f32, health.color(p)));
    component_card(p, icon, label, health, body)
}

fn hdd_card(sys: &gologah::hw::SystemInfo, p: &Pal) -> El {
    match sys.disks.iter().find(|d| d.kind == "HDD") {
        Some(d) => {
            let free_pct = d.available_bytes as f64 / d.total_bytes.max(1) as f64 * 100.0;
            disk_card(
                p,
                &HDD_ICON,
                t("هارد دیسک", "HDD"),
                d,
                Health::from_disk_free(free_pct as f32),
            )
        }
        None => empty_card(
            p,
            t("هارد دیسک", "HDD"),
            t("هارد دیسک پیدا نشد", "No HDD found"),
        ),
    }
}

fn ssd_card(sys: &gologah::hw::SystemInfo, p: &Pal) -> El {
    match sys.disks.iter().find(|d| d.kind == "SSD") {
        Some(d) => {
            let free_pct = d.available_bytes as f64 / d.total_bytes.max(1) as f64 * 100.0;
            disk_card(
                p,
                &SSD_ICON,
                t("اس اس دی", "SSD"),
                d,
                Health::from_disk_free(free_pct as f32),
            )
        }
        None => empty_card(
            p,
            t("اس اس دی", "SSD"),
            t("اس اس دی پیدا نشد", "No SSD found"),
        ),
    }
}

fn empty_card(p: &Pal, label: &str, note: &str) -> El {
    card(p)
        .padding(16.0)
        .gap(8.0)
        .w_full()
        .grow(1.0)
        .min_w(240.0)
        .child(text(label).font(SMALL_STRONG).color(p.muted))
        .child(text(note).font(SMALL).color(p.muted))
}
