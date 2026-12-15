// "Drivers" page: detected GPU drivers and motherboard firmware, each with an
// "Update" button. Up-to-date entries show a disabled "Updated" button.
use super::{page, scroller};
use crate::State;
use crate::style::{BODY, BODY_STRONG, H2, Pal, SMALL, SMALL_STRONG, banner, button, card};
use gologah::drivers::{DriverAction, DriverInfo, DriverKind, DriverStatus};
use gologah::i18n::t;
use rune::{Color, Direction, El, col, el, row, text};
use rune_kit::{Kit, TextField};

pub fn view(s: &State, p: &Pal, kit: &Kit) -> El {
    let header = col()
        .w_full()
        .gap(4.0)
        .child(
            text(t("به‌روزرسانی درایور و فیرم‌ور", "Driver & firmware updates"))
                .font(H2)
                .color(p.text),
        )
        .child(
            text(t(
                "درایورهای کارت گرافیک و فیرم‌ور شناسایی‌شده روی این سیستم. دکمه‌ی «بروزرسانی» فیرم‌ور را از طریق fwupd به‌روز می‌کند و برای درایورهای گرافیکی صفحه‌ی دانلود سازنده را باز می‌کند.",
                "Detected graphics drivers and motherboard firmware. Update runs fwupd for firmware; for graphics drivers it opens the vendor's download page.",
            ))
            .font(SMALL)
            .color(p.muted)
            .wrap(),
        );

    // ── search bar ───────────────────────────────────────────────────
    let search_field = TextField::new(t("جستجو…", "Search…"), &s.dw_search)
        .hide_label()
        .on_edit(|s: &mut State| &mut s.dw_search)
        .build(kit);

    let toolbar = card(p).w_full().child(search_field);

    // ── body ───────────────────────────────────────────────────────────
    let query = s.dw_search.text.trim().to_lowercase();

    let visible: Vec<&DriverInfo> = s
        .drivers
        .iter()
        .filter(|d| {
            query.is_empty()
                || d.name.to_lowercase().contains(&query)
                || d.kind.label().to_lowercase().contains(&query)
        })
        .collect();

    let body = if s.drivers_loading {
        col().w_full().child(
            text(t("در حال بررسی…", "Checking…"))
                .font(BODY)
                .color(p.muted),
        )
    } else if s.drivers.is_empty() {
        col().w_full().child(
            text(t(
                "هیچ درایور یا فیرم‌ور پیدا نشد.",
                "No drivers or firmware found.",
            ))
            .font(BODY)
            .color(p.muted),
        )
    } else if visible.is_empty() {
        col().w_full().child(
            text(t(
                "نتیجه‌ای برای این جستجو نیست.",
                "No results match your search.",
            ))
            .font(BODY)
            .color(p.muted),
        )
    } else {
        let mut list = col().w_full().gap(6.0);
        for (idx, driver) in visible.into_iter().enumerate() {
            list = list.child(driver_row(driver, idx, p));
        }
        list
    };

    let mut content = page("drivers-page").child(header).child(toolbar);

    if let Some(err) = &s.driver_error {
        content = content.child(banner(p, p.crit, t("خطا", "Error"), err));
    }

    content = content.child(body);

    scroller("drivers-scroll", content)
}

// ── one row ────────────────────────────────────────────────────────────

fn driver_row(driver: &DriverInfo, idx: usize, p: &Pal) -> El {
    let name = driver.name.clone();
    let url = driver.vendor_url.clone();
    let kind = driver.kind;
    let status = driver.status;
    let action = driver.action;
    let version = driver.version.clone();
    let available_version = driver.available_version.clone();
    let vendor = driver.vendor.clone();

    let model = match &vendor {
        Some(v) if !v.is_empty() => format!("{v} — {name}"),
        _ => name.clone(),
    };

    let version_label = match (&version, &available_version) {
        (Some(cur), Some(avail)) if avail != cur => format!("{cur} → {avail}"),
        (Some(cur), _) => format!("v{cur}"),
        _ => String::new(),
    };

    let key_s: &'static str = Box::leak(format!("drv-row-{idx}").into_boxed_str());
    let act_s: &'static str = Box::leak(format!("drv-act-{idx}").into_boxed_str());

    let name_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    text(&model)
                        .font(BODY_STRONG)
                        .color(p.text)
                        .dir(Direction::Ltr)
                        .truncate(),
                )
                .child(kind_badge(kind, p))
                .children(if version_label.is_empty() {
                    None
                } else {
                    Some(
                        text(version_label)
                            .font(SMALL)
                            .color(p.muted)
                            .dir(Direction::Ltr),
                    )
                }),
        )
        .child(
            text(match status {
                DriverStatus::UpToDate => t("به‌روز است", "Up to date"),
                DriverStatus::UpdateAvailable => t("به‌روزرسانی موجود است", "Update available"),
                DriverStatus::Unknown => t("نامشخص", "Unknown"),
            })
            .font(SMALL)
            .color(p.muted)
            .dir(Direction::Auto),
        );

    let updated = matches!(status, DriverStatus::UpToDate);
    let action_btn = if updated {
        el().key(act_s)
            .role("button")
            .label(t("به‌روز شده است", "Updated").to_string())
            .focusable(true)
            .px(16.0)
            .py(7.0)
            .radius(8.0)
            .fill(p.card)
            .border(1.0, p.border)
            .child(
                text(t("به‌روز شده است", "Updated"))
                    .font(SMALL_STRONG)
                    .color(p.muted),
            )
    } else {
        match action {
            DriverAction::Update => button(p, act_s, t("بروزرسانی", "Update"), true)
                .on_press(move |s: &mut State| crate::update_driver(s, name.clone())),
            DriverAction::VendorSite => button(p, act_s, t("سایت سازنده", "Vendor site"), false)
                .on_press(move |_s: &mut State| {
                    let Some(url) = url.as_deref() else { return };
                    let _ = crate::settings::open_path(std::path::Path::new(url));
                }),
        }
    };

    card(p).key(key_s).w_full().child(
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(name_col)
            .child(action_btn),
    )
}

// ── badges ─────────────────────────────────────────────────────────────

fn kind_badge(kind: DriverKind, p: &Pal) -> El {
    let (label, c) = match kind {
        DriverKind::Gpu => (t("گرافیک", "GPU"), p.info),
        DriverKind::Motherboard => (t("مادربرد", "Motherboard"), p.warn),
        DriverKind::Firmware => (t("فیرم‌ور", "Firmware"), p.accent),
    };
    el().px(7.0)
        .py(1.0)
        .radius(8.0)
        .fill(Color { a: 0.15, ..c })
        .border(1.0, Color { a: 0.5, ..c })
        .child(text(label).font(SMALL_STRONG).color(c).dir(Direction::Ltr))
}
