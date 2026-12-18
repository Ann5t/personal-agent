#![windows_subsystem = "windows"]
use slint::{ComponentHandle, Timer, TimerMode};
use std::{
    env,
    time::{Duration, Instant},
};

use std::cell::Cell;
include!("reader.rs");
fn setup(ui: &Lab) -> Timer {
    let dir = env::current_exe().unwrap().parent().unwrap().to_owned();
    let data = std::fs::read_to_string(dir.join("history.md"))
        .unwrap_or_else(|_| include_str!("sample.md").to_owned());
    let (before, last) = data
        .rsplit_once("### Personal Agent")
        .unwrap_or(("### 你\n\n示例对话", &data));
    let mut records = parse(include_str!("lesson.md"));
    records.extend(parse(include_str!("mixed.md")));
    records.extend(parse(before));
    if let Some(pos) = records
        .iter()
        .position(|m| m.body.contains("FL Clash") && m.kind == "heading")
    {
        let extra = parse(&format!(
            "### 渲染插页 · 光学示例（非历史原文）\n\n{}\n\n### 继续原对话",
            include_str!("sample.md")
        ));
        records.splice(pos..pos, extra);
    }
    ui.set_rows(turns(records));
    ui.set_sample(Rc::new(VecModel::from(parse(include_str!("sample.md")))).into());
    if let Ok(pic) = slint::Image::load_from_path(&dir.join("preview.png")) {
        ui.set_shot(pic);
    }
    let full = parse(last);
    eprintln!(
        "history: {} + {} blocks",
        ui.get_rows().row_count(),
        full.len()
    );
    let tail = Rc::new(VecModel::from(full.clone()));
    ui.set_tail(tail.clone().into());
    let index = Rc::new(Cell::new(full.len()));
    let count = Rc::new(Cell::new(0usize));
    let weak = ui.as_weak();
    let size = full.len();
    ui.on_play({
        let (tail, index, count) = (tail.clone(), index.clone(), count.clone());
        move || {
            let u = weak.unwrap();
            if index.get() == size {
                tail.set_vec(Vec::new());
                index.set(0);
                count.set(0);
            }
            u.set_paused(u.get_playing());
            u.set_playing(!u.get_playing());
        }
    });
    let (study, discussion) = (
        Cell::new(slint::SharedString::default()),
        Cell::new(slint::SharedString::default()),
    );
    let weak = ui.as_weak();
    ui.on_switch_draft(move |history| {
        let u = weak.unwrap();
        let (next, prev) = if history {
            (&discussion, &study)
        } else {
            (&study, &discussion)
        };
        prev.set(u.get_draft());
        u.set_draft(next.take());
    });
    let weak = ui.as_weak();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(48), move || {
        let Some(u) = weak.upgrade() else { return };
        if !u.get_playing() {
            return;
        }
        let i = index.get();
        let Some(row) = full.get(i) else {
            u.set_playing(false);
            return;
        };
        let mut shown = row.clone();
        let n = count.get();
        let end = row.body[n..]
            .char_indices()
            .nth(4)
            .map(|(j, _)| j + n)
            .unwrap_or(row.body.len());
        if row.cells.row_count() == 0
            && row.kind != "math"
            && row.equations.row_count() == 0
            && end < row.body.len()
        {
            shown.body = row.body[..end].into();
            shown.marked = shown.body.clone();
            shown.rich = slint::StyledText::from_plain_text(&shown.body);
            count.set(end);
        } else {
            count.set(0);
            index.set(i + 1);
        }
        if n == 0 {
            tail.push(shown);
        } else {
            tail.set_row_data(i, shown);
        }
        if index.get() == full.len() {
            u.set_playing(false);
        }
    });
    timer
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    let args: Vec<_> = env::args().collect();
    let flag = |s: &str| args.iter().any(|v| v == s);
    let bench = flag("--bench");
    let check = flag("--check");
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()?;
    let ui = Lab::new()?;
    let weak = ui.as_weak();
    ui.on_replay(move || {
        let u = weak.unwrap();
        u.set_splash(true);
        let w = u.as_weak();
        Timer::single_shot(Duration::from_millis(520), move || {
            if let Some(v) = w.upgrade() {
                v.set_splash(false)
            }
        });
    });
    selection::install(&ui);
    install_flow(&ui);
    let _stream = setup(&ui);
    if flag("--narrow") {
        ui.window().set_size(slint::LogicalSize::new(410., 780.));
    }
    ui.show()?;
    let weak = ui.as_weak();
    Timer::single_shot(Duration::from_millis(360), move || {
        if let Some(u) = weak.upgrade() {
            u.set_splash(false)
        }
    });
    let timer = Timer::default();
    if bench || check {
        let weak = ui.as_weak();
        let mut n = 0;
        let mut began = false;
        let mut dragged = 0.;
        timer.start(
            TimerMode::Repeated,
            Duration::from_millis(if check { 480 } else { 8 }),
            move || {
                let u = weak.unwrap();
                let t = start.elapsed().as_secs_f32();
                if check {
                    if n == 0 {
                        u.set_draft(
                            (1..=40)
                                .map(|i| format!("第 {i} 行，检查输入光标与底部留白。"))
                                .collect::<Vec<_>>()
                                .join("\n")
                                .into(),
                        );
                        u.set_splash(false);
                        u.set_theme(1);
                    }
                    if n >= 1 {
                        let buf = u.window().take_snapshot().unwrap();
                        let mut data =
                            format!("P6\n{} {}\n255\n", buf.width(), buf.height()).into_bytes();
                        for p in buf.as_bytes().chunks_exact(4) {
                            data.extend_from_slice(&p[..3]);
                        }
                        std::fs::write(format!("cpu-{n}.ppm"), data).unwrap();
                        match n {
                            1 => {
                                u.set_history(false);
                                u.set_controls(true);
                                u.set_theme(2);
                                u.set_type_size(18);
                                u.set_spacing_size(22);
                                u.set_note(true);
                                u.set_focus_point(0.82);
                            }
                            2 => {
                                u.set_history(true);
                                u.invoke_bottom();
                                u.set_controls(false);
                                u.window().set_size(slint::LogicalSize::new(410., 700.));
                            }
                            3 => {
                                u.set_history(false);
                                u.invoke_optical_end();
                            }
                            4 => {
                                u.invoke_optical_end();
                            }
                            5 => {
                                selection::check_mixed(u.window());
                                u.set_history(true);
                                u.invoke_play();
                                u.invoke_bottom();
                            }
                            6 => {
                                u.invoke_travel(0.42);
                            }
                            7 => {
                                eprintln!(
                                    "read Y {} edit height {}",
                                    u.invoke_offset(),
                                    u.invoke_editor_height()
                                );
                                u.set_history(false);
                            }
                            8 => {
                                u.set_history(true);
                            }
                            9 => {
                                eprintln!(
                                    "restored Y {} draft {}",
                                    u.invoke_offset(),
                                    u.get_draft().chars().count()
                                );
                                u.set_draft("".into());
                                u.set_rows(turns(parse(
                                    &"第一行测试文字。\n\n第二段选区测试。\n\n".repeat(80),
                                )));
                                u.invoke_travel(0.);
                            }
                            10..=13 => {
                                use slint::{
                                    LogicalPosition,
                                    platform::{PointerEventButton, WindowEvent},
                                };
                                let win = u.window();
                                let position = LogicalPosition::new(60., 69.);
                                let button = PointerEventButton::Left;
                                eprintln!("drag {n} y={}", u.invoke_offset());
                                match n {
                                    10 => {
                                        win.dispatch_event(WindowEvent::PointerPressed {
                                            position,
                                            button,
                                        });
                                        win.dispatch_event(WindowEvent::PointerMoved {
                                            position: LogicalPosition::new(110., 645.),
                                        });
                                    }
                                    11 => {
                                        assert!(u.invoke_offset() < 0.);
                                        dragged = u.invoke_offset();
                                        win.dispatch_event(WindowEvent::PointerMoved { position });
                                    }
                                    12 => {
                                        assert!(u.invoke_offset() > dragged);
                                        win.dispatch_event(WindowEvent::PointerReleased {
                                            position,
                                            button,
                                        });
                                    }
                                    _ => {
                                        assert!(!u.global::<Pick>().get_dragging());
                                        u.set_type_size(14);
                                        u.set_spacing_size(16);
                                        u.set_playing(false);
                                        u.set_shot(Default::default());
                                        u.set_rows(turns(parse(
                                            include_str!("lesson.md")
                                                .split_once("## 从薄透镜到厚透镜")
                                                .unwrap()
                                                .1,
                                        )));
                                        u.invoke_travel(0.);
                                    }
                                }
                            }
                            14..=16 => {
                                selection::check_displays(u.window());
                                match n {
                                    14 => u.window().set_size(slint::LogicalSize::new(620., 740.)),
                                    15 => u.window().set_size(slint::LogicalSize::new(960., 780.)),
                                    _ => {
                                        u.set_touch_mode(true);
                                        u.set_history(false);
                                        u.set_controls(false);
                                        u.set_spacing_size(16);
                                        u.set_type_size(14);
                                        u.set_note(false);
                                        u.set_focus_point(0.69);
                                        u.invoke_slide(5000.);
                                    }
                                }
                            }
                            17 => u.window().set_size(slint::LogicalSize::new(936., 354.)),
                            18 => {
                                assert!(u.invoke_hits_focus(596., 154.), "landscape focus hit");
                                assert!(!u.invoke_hits_focus(50., 150.));
                                u.invoke_shift_focus(67.);
                                assert!((u.get_focus_point() - 0.79054).abs() < 0.002);
                            }
                            19 => {
                                u.set_note(true);
                                u.invoke_slide(-245.);
                            }
                            20 => {
                                eprintln!("landscape focus drag OK");
                                u.set_theme(1);
                                u.invoke_optical_end();
                            }
                            21 => u.window().set_size(slint::LogicalSize::new(400., 820.)),
                            22 => u.invoke_optical_end(),
                            23 => {
                                u.set_history(true);
                                u.set_follow(false);
                                u.set_rows(turns(parse(include_str!("lesson.md"))));
                                u.set_type_size(15);
                                u.set_touch_mode(false);
                                u.set_draft("".into());
                                u.window().set_size(slint::LogicalSize::new(1220., 740.));
                                u.invoke_travel(0.);
                            }
                            24 => u.window().set_size(slint::LogicalSize::new(720., 888.)),
                            25 => {
                                u.set_touch_mode(true);
                                u.window().set_size(slint::LogicalSize::new(400., 820.));
                            }
                            26 => {
                                u.set_safe_left(43.);
                                u.window().set_size(slint::LogicalSize::new(886., 376.));
                            }
                            27 => {
                                let left = u.get_content_left();
                                let right = u.get_content_right();
                                assert!(left > 43. && left > right && left - right < 43.);
                                u.set_safe_left(0.);
                                u.set_safe_right(43.);
                                assert!((u.get_content_left() - right).abs() < 0.1);
                                assert!((u.get_content_right() - left).abs() < 0.1);
                                u.set_safe_right(0.);
                                assert_eq!(u.get_content_left(), u.get_content_right());
                                u.set_safe_left(43.);
                                u.set_controls(true);
                                u.set_theme(2);
                            }
                            28 => {
                                u.set_controls(false);
                                u.set_type_size(18);
                                u.set_safe_left(0.);
                                u.window().set_size(slint::LogicalSize::new(400., 820.));
                            }
                            29 => {
                                u.set_rows(turns(parse(&include_str!("lesson.md").repeat(3))));
                                u.invoke_travel(0.);
                            }
                            30 => {
                                u.invoke_slide(-525.);
                            }
                            31 => {
                                assert!(u.get_current_turn() > 0);
                                u.window().set_size(slint::LogicalSize::new(886., 376.));
                            }
                            32 => {
                                assert!((u.get_restored_depth() - 12.).abs() < 1.);
                                u.window().set_size(slint::LogicalSize::new(400., 820.));
                            }
                            33 => {
                                assert!((u.get_restored_depth() - 12.).abs() < 1.);
                                assert!(
                                    (u.invoke_offset() + 525.).abs() < 2.,
                                    "rotation offset {}",
                                    u.invoke_offset()
                                );
                                eprintln!(
                                    "portrait-landscape-portrait offset {}",
                                    u.invoke_offset()
                                );
                            }
                            34 => {
                                slint::quit_event_loop().unwrap();
                            }
                            _ => slint::quit_event_loop().unwrap(),
                        }
                    }
                } else if t > 8. {
                    eprintln!("ticks {n}");
                    slint::quit_event_loop().unwrap();
                } else if t > 2. {
                    if !began {
                        u.invoke_play();
                        began = true;
                    }
                    u.invoke_travel(0.5 - 0.5 * ((t - 2.) * 2.).cos());
                }
                n += 1;
            },
        );
    }
    slint::run_event_loop()?;
    Ok(())
}

#[test]
fn retains_heading_levels_and_roles() {
    let rows = parse("# 主题\n\n## 章节\n\n### 小节\n\n### 你\n\n普通正文");
    assert_eq!(
        rows.iter().map(|r| r.level).collect::<Vec<_>>(),
        [1, 2, 3, 3, 0]
    );
    assert_eq!(rows[3].kind, "role");
}
#[test]
fn mixed_reading() {
    let rows = parse("取 **两倍** ，令 $f_1=74$，运行 `calc(r)`。");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].equations.row_data(0).unwrap().src, "$f_1=74$");
    assert_eq!(
        rows[0].body.replace(flow::is_slot, "公式"),
        "取 两倍 ，令 公式，运行 calc(r)。"
    );
    let s = format!("{:?}", rows[0].rich);
    assert!(s.contains("Strong") && s.contains("Code"), "{s}");
}
#[test]
fn verbatim() {
    assert_eq!(parse("原\u{e001}文")[0].body, "原\u{e001}文");
    assert!(parse("~~~\n**x**\n~~~")[0].body.contains("**x**"));
}
#[test]
fn inline_fraction() {
    let rows = parse(r"读 $f=\frac{R}{2(n-1)}$ 与 $\sqrt{a+b}$。");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].equations.row_count(), 2);
    assert_eq!(parse(r"$\frac{a}{b}$")[0].kind, "math");
}
#[test]
fn displays_preserve_source() {
    let src = include_str!("lesson.md");
    let rows = parse(src);
    let formulas = rows
        .iter()
        .filter(|r| r.kind == "math")
        .map(|r| r.body.to_string())
        .collect::<Vec<_>>();
    let expected = src
        .split("$$")
        .skip(1)
        .step_by(2)
        .map(|f| format!("$${f}$$"))
        .collect::<Vec<_>>();
    assert_eq!(formulas, expected);
    assert_eq!(formulas.len(), 2);
    assert!(rows.iter().any(|r| r.quote));
    assert!(rows.iter().any(|r| r.bullet && r.body.starts_with("1.")));
}

#[test]
fn mixed_message_folds_without_swallowing_reply() {
    let rows = turns(parse(include_str!("mixed.md")));
    assert_eq!(rows.row_count(), 2);
    let user = rows.row_data(0).unwrap();
    assert!(user.force && user.first.mine);
    for kind in ["math", "code"] {
        assert!(user.rest.iter().any(|part| part.kind == kind));
    }
    assert!(!rows.row_data(1).unwrap().first.mine);
}

#[test]
fn lens_values_use_tex_and_respond_to_drag() {
    for (f, angle) in [(74, "-67.6"), (100, "-50.0")] {
        let rows = lens_steps(f);
        assert!(
            rows.iter()
                .any(|r| r.kind == "math" && r.picture.size().width > 0)
        );
        let equations = &rows.last().unwrap().equations;
        assert!(
            equations
                .iter()
                .any(|e| e.src.contains(&format!(r"{f}\,\mathrm{{mm}}")))
        );
        assert!(equations.iter().any(|e| e.src.contains(angle)));
    }
}

#[test]
fn lesson_symbols_are_tex() {
    assert!(include_str!("lesson.md").contains("这里用 $P$ 表示"));
}
