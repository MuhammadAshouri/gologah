// "Hardware test" page: stress CPU / RAM / disk while sampling temperatures,
// then compare the results against standard safe ranges.

use super::{page, scroller};
use crate::style::{
    BODY_STRONG, H2, NUMBER, Pal, SMALL, SMALL_STRONG, button, card, label_value, pill,
};
use crate::{State, empty_note, start_hwtest, stop_hwtest};
use gologah::hwtest::{self, TempStatus, TestKind, TestResult, TestState, standard_benchmarks};
use gologah::i18n::{ltr, t};
use rune::{Color, Direction, El, col, row, spacer, text};

pub fn view(s: &State, p: &Pal) -> El {
    let kinds = [
        (TestKind::Cpu, "hwtest-cpu"),
        (TestKind::Ram, "hwtest-ram"),
        (TestKind::Disk, "hwtest-disk"),
        (TestKind::Full, "hwtest-full"),
    ];
    let selected_kind = s.hwtest_kind;
    let kind_controls = row()
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .children(kinds.into_iter().map(|(kind, key)| {
            let active = selected_kind == kind;
            button(p, key, kind.label(), active).on_press(move |s: &mut State| {
                s.hwtest_kind = kind;
            })
        }));

    let durations = [
        (30, t("۳۰ ثانیه", "30 s")),
        (60, t("۱ دقیقه", "1 min")),
        (120, t("۲ دقیقه", "2 min")),
    ];
    let duration_ctrls = row()
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .children(durations.into_iter().map(|(secs, label)| {
            let active = s.hwtest_duration_secs == secs;
            button(
                p,
                match secs {
                    30 => "hwtest-dur-30",
                    60 => "hwtest-dur-60",
                    _ => "hwtest-dur-120",
                },
                label,
                active,
            )
            .on_press(move |s: &mut State| {
                s.hwtest_duration_secs = secs;
            })
        }));

    let running = s.hwtest_state == TestState::Running;
    let action = if running {
        button(p, "hwtest-stop", t("توقف", "Stop"), false).on_press(stop_hwtest)
    } else if let Some(_result) = &s.hwtest_result {
        button(p, "hwtest-rerun", t("اجرا دوباره", "Run again"), true)
            .on_press(move |s: &mut State| start_hwtest(s, s.hwtest_kind, s.hwtest_duration_secs))
    } else {
        button(p, "hwtest-start", t("شروع تست", "Start test"), true)
            .on_press(move |s: &mut State| start_hwtest(s, s.hwtest_kind, s.hwtest_duration_secs))
    };

    let intro = card(p)
        .w_full()
        .child(title(
            p,
            t("تست سخت‌افزار", "Hardware stress test"),
            t(
                "پردازنده، رم و دیسک را زیر بار قرار می‌دهد و دمای پردازنده و کارت گرافیک را سنجش می‌کند، سپس نتیجه را مقایسه با آیه‌هاست.",
                "Loads the CPU, RAM and disk while measuring CPU and GPU temperatures, then compares the results against standard safe temperature benchmarks.",
            ),
        ))
        .child(
            text(t("نوع تست", "Test type")).font(SMALL_STRONG).color(p.muted)
        )
        .child(kind_controls)
        .child(
            text(t("مدت زمان", "Duration")).font(SMALL_STRONG).color(p.muted)
        )
        .child(duration_ctrls)
        .child(
            row().w_full().gap(8.0).center_y()
                .child(action)
                .child(spacer())
                .child(
                    text(if running {
                        t("در حال اجرا… لطفاً صبر کنید.", "Running… please wait.")
                    } else {
                        t("عملیات فقط‌خواندن و ایمن است.", "Read-only and safe.")
                    })
                    .font(SMALL)
                    .color(p.muted)
                    .dir(Direction::Auto),
                ),
        );

    let status_card = if running {
        status_running_card(p)
    } else if let Some(result) = &s.hwtest_result {
        status_result_card(p, result)
    } else {
        empty_note(p, t("هنوز تستی اجرا نشده است", "No test has been run yet"))
    };

    let history = history_card(s, p);

    scroller(
        "hwtest-scroll",
        page("hwtest-page")
            .child(intro)
            .child(status_card)
            .child(history),
    )
}

fn title(p: &Pal, title: &str, hint: &str) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(text(title).font(H2).color(p.text))
        .child(text(hint).font(SMALL).color(p.muted).wrap())
}

fn status_running_card(_p: &Pal) -> El {
    card(_p)
        .w_full()
        .child(
            text(t("تست در حال اجرا", "Test running"))
                .font(H2)
                .color(_p.text),
        )
        .child(
            text(t(
                "لطفاً صبر کنید… تست پردازنده، رم و دیسک را بار می‌زند.",
                "Please wait… the test is stressing the CPU, RAM and disk.",
            ))
            .font(SMALL)
            .color(_p.muted)
            .wrap(),
        )
        .child(
            button(_p, "hwtest-stop-now", t("توقف فوری", "Stop now"), false).on_press(stop_hwtest),
        )
}

fn status_color(s: TempStatus, p: &Pal) -> Color {
    match s {
        TempStatus::Critical => p.crit,
        TempStatus::Warning => p.crit,
        TempStatus::Hot => p.warn,
        TempStatus::Warm => p.info,
        TempStatus::Normal => p.ok,
        TempStatus::Cool => p.ok,
    }
}

fn status_result_card(p: &Pal, result: &TestResult) -> El {
    let passed = result.passed;
    let status_label = if passed {
        t("تست موفق بود", "Test passed")
    } else {
        t("تست با هشدار تکمیل شد", "Test completed with warnings")
    };
    let status_color_val = status_color(result.cpu_status, p);

    let benchmarks = standard_benchmarks();
    let cpu_bench = benchmarks.iter().find(|b| b.component == "cpu");
    let gpu_bench = benchmarks.iter().find(|b| b.component == "gpu");

    let cpu_status = result.cpu_status;
    let test_ram = matches!(result.kind, TestKind::Ram | TestKind::Full);
    let test_disk = matches!(result.kind, TestKind::Disk | TestKind::Full);

    let temp_detail =
        |bench: Option<&hwtest::TempBenchmark>, max: Option<f32>, avg: Option<f32>| -> El {
            let mut c = col().w_full().gap(4.0);
            if let Some(max) = max {
                c = c.child(label_value(p, t("حداکثری", "Max"), format!("{max:.1} °C")));
            }
            if let Some(avg) = avg {
                c = c.child(label_value(p, t("میانگین", "Avg"), format!("{avg:.1} °C")));
            }
            if let Some(b) = bench {
                c = c.child(label_value(
                    p,
                    t("حد آمنة", "Safe limit"),
                    format!("{:.0} °C", b.warning),
                ));
            }
            c
        };

    let cpu_section = card(p)
        .w_full()
        .child(text(t("پردازنده", "CPU")).font(SMALL_STRONG).color(p.text))
        .child(
            row()
                .w_full()
                .gap(14.0)
                .center_y()
                .child(pill(cpu_status.label(), status_color(cpu_status, p)))
                .child(spacer())
                .child(
                    text(format!("{:.0}%", result.max_cpu_util))
                        .font(NUMBER)
                        .color(p.text),
                ),
        )
        .child(temp_detail(
            cpu_bench,
            result.max_cpu_temp,
            result.avg_cpu_temp,
        ));

    let gpu_section = result.max_gpu_temp.map(|max_gpu| {
        let gpu_status = result.gpu_status.unwrap_or(TempStatus::Normal);
        card(p)
            .w_full()
            .child(
                text(t("کارت گرافیک", "GPU"))
                    .font(SMALL_STRONG)
                    .color(p.text),
            )
            .child(
                row()
                    .w_full()
                    .gap(14.0)
                    .center_y()
                    .child(pill(gpu_status.label(), status_color(gpu_status, p)))
                    .child(spacer())
                    .child(text("—").font(NUMBER).color(p.text)),
            )
            .child(temp_detail(gpu_bench, Some(max_gpu), result.avg_gpu_temp))
    });

    let ram_section = test_ram.then(|| {
        let ram_status = if result.ram_ok {
            TempStatus::Normal
        } else {
            TempStatus::Critical
        };
        card(p)
            .w_full()
            .child(text(t("رم", "RAM")).font(SMALL_STRONG).color(p.text))
            .child(
                row()
                    .w_full()
                    .gap(14.0)
                    .center_y()
                    .child(pill(ram_status.label(), status_color(ram_status, p)))
                    .child(spacer())
                    .child(
                        text(format!("{:.0} MiB/s", result.ram_mbps))
                            .font(NUMBER)
                            .color(p.text),
                    ),
            )
    });

    let disk_section = test_disk.then(|| {
        let disk_status = if result.disk_ok {
            TempStatus::Normal
        } else {
            TempStatus::Critical
        };
        card(p)
            .w_full()
            .child(text(t("دیسک", "Disk")).font(SMALL_STRONG).color(p.text))
            .child(
                row()
                    .w_full()
                    .gap(14.0)
                    .center_y()
                    .child(pill(disk_status.label(), status_color(disk_status, p)))
                    .child(spacer())
                    .child(
                        text(format!(
                            "W {:.0} / R {:.0} MiB/s",
                            result.disk_write_mbps, result.disk_read_mbps
                        ))
                        .font(NUMBER)
                        .color(p.text),
                    ),
            )
    });

    let mut sections = col()
        .w_full()
        .gap(10.0)
        .child(text(status_label).font(BODY_STRONG).color(status_color_val))
        .child(cpu_section);
    if let Some(g) = gpu_section {
        sections = sections.child(g);
    }
    if let Some(r) = ram_section {
        sections = sections.child(r);
    }
    if let Some(d) = disk_section {
        sections = sections.child(d);
    }

    let advice = if passed {
        t(
            "دماها در حد مجاز باقی ماندند. سیستم پایدار است.",
            "Temperatures stayed within safe limits; the system is stable.",
        )
    } else {
        t(
            "دما در حد هشدار یا خطر رسید. خنک‌کننده را بررسی کنید.",
            "Temperature reached warning or critical levels; check your cooling.",
        )
    };

    card(p)
        .w_full()
        .child(title(p, t("نتیجه تست", "Test result"), advice))
        .child(sections)
}

fn history_card(s: &State, p: &Pal) -> El {
    let sessions = s
        .storage
        .as_ref()
        .and_then(|storage| storage.hwtest_sessions(50).ok())
        .unwrap_or_default();
    if sessions.is_empty() {
        return empty_note(p, t("بدون تاریخچه تست", "No test history yet"));
    }
    let list = col()
        .w_full()
        .gap(6.0)
        .child(text(t("تست‌های گذشته", "Past tests")).font(H2).color(p.text))
        .children(sessions.into_iter().map(|session| {
            let passed = session.passed;
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .radius(10.0)
                .fill(p.card)
                .border(1.0, p.border)
                .child(pill(
                    if passed {
                        t("موفق", "Passed")
                    } else {
                        t("هشدار", "Warning")
                    },
                    if passed { p.ok } else { p.warn },
                ))
                .child(
                    text(session.kind.label())
                        .font(SMALL)
                        .color(p.text)
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    text(format!("{:.0}s", session.duration_secs))
                        .font(SMALL_STRONG)
                        .color(p.muted)
                        .dir(Direction::Ltr),
                )
                .child(
                    text(ltr(&session.started_at))
                        .font(SMALL)
                        .color(p.muted)
                        .dir(Direction::Ltr),
                )
        }));
    card(p).w_full().child(list)
}
