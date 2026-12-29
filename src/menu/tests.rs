use super::actions::{key_event_json, module_context_json};
use super::login_view::draw_login_screen;
use super::main_view::{draw, menu_window_start};
use super::notify::{NoticeKind, Popup, ToastCenter};
use super::palette_editor_view::draw_palette_editor;
use super::picker_view::draw_palette_picker;
use super::state::*;
use super::widgets::*;

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use crate::netease_cdp::{self, CdpProgress};
use crate::playback::{is_netease_app, track_title_matches};
use crate::smtc::{self, NowPlaying};

use crate::audio::{self, AudioSnapshot, EQ_BARS};
use crate::color::{self, Rgb};
use crate::playback::LyricState;
use crate::plugins::{Registry, builtin_categories};
use crate::ui::display_width;



    #[test]
    fn collapsed_shows_only_categories_and_quit() {
        let cats = builtin_categories();
        let rows = visible_rows(&cats, &[false, false, false]);
        assert_eq!(rows.len(), cats.len() + 1);
        assert!(matches!(rows[0], Row::Category(0)));
        assert!(matches!(rows.last(), Some(Row::Quit)));
    }

    #[test]
    fn expanded_inserts_items_below_category() {
        let cats = builtin_categories();
        let mut expanded = vec![false; cats.len()];
        expanded[0] = true;
        let rows = visible_rows(&cats, &expanded);
        assert!(matches!(rows[0], Row::Category(0)));
        assert!(matches!(rows[1], Row::Item(0, 0)));
        assert!(matches!(rows[cats[0].items.len()], Row::Item(0, _)));
        assert!(matches!(rows[cats[0].items.len() + 1], Row::Category(1)));
    }

    #[test]
    fn palette_picker_lists_all_builtin_palettes_and_cover_option() {
        assert_eq!(
            picker_option_count(),
            1 + color::PALETTES.len() + color::custom_palettes().len() + 1
        );
        assert_eq!(current_picker_index(true, &color::PALETTES[0]), 0);
        assert_eq!(current_picker_index(false, &color::PALETTES[3]), 4);
        let mut out = Vec::new();
        let last_cover = color::dynamic_palette(
            "封面 #9D1015".into(),
            vec![
                Rgb::new(69, 7, 9),
                Rgb::new(157, 16, 21),
                Rgb::new(220, 120, 120),
            ],
        );
        draw_palette_picker(
            &mut out,
            last_cover,
            0,
            Some(last_cover),
            true,
            1.2,
            100,
            24,
            true,
        )
        .unwrap();
        let raw = String::from_utf8_lossy(&out);
        // 去掉 ANSI 颜色转义后再断言可见文本（高亮行逐字符着色）
        let mut text = String::new();
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                while let Some(c) = chars.next() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                text.push(ch);
            }
        }
        assert!(text.contains("跟随封面"));
        assert!(text.contains("封面 #9D1015"));
        assert!(text.contains("新建自定义配色"));
        assert!(text.contains("Enter 应用"));
        // 太窄时只画“窗口太小”，不会越界输出整屏
        let mut tiny = Vec::new();
        draw_palette_picker(&mut tiny, &color::PALETTES[0], 0, None, true, 0.0, 30, 10, true).unwrap();
        let tiny_text = String::from_utf8_lossy(&tiny);
        assert!(tiny_text.contains("窗口太小"));
    }

    #[test]
    fn palette_editor_draws_fields_preview_and_save_hint() {
        let mut ed = PaletteEditor::new(
            None,
            "霓虹测试".into(),
            [Rgb::new(10, 20, 30), Rgb::new(40, 50, 60), Rgb::new(70, 80, 90)],
        );
        ed.row = 1;
        ed.channel = 2;
        let mut out = Vec::new();
        draw_palette_editor(
            &mut out,
            &ed,
            &color::PALETTES[1],
            1.4,
            96,
            26,
            true,
        )
        .unwrap();
        let raw = String::from_utf8_lossy(&out);
        let mut text = String::new();
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                while let Some(c) = chars.next() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                text.push(ch);
            }
        }
        assert!(text.contains("配色工坊"));
        assert!(text.contains("霓虹测试"));
        assert!(text.contains("色标 1"));
        assert!(text.contains("#0A141E"));
        assert!(text.contains("三个色标实时渐变预览"));
        assert!(text.contains("保存并应用"));
        assert!(text.contains("Ctrl+S"));
        let mut tiny = Vec::new();
        draw_palette_editor(&mut tiny, &ed, &color::PALETTES[0], 0.0, 30, 10, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }

    #[test]
    fn dll_module_context_and_key_events_encode_expected_fields() {
        let reg = Registry::empty();
        let p = &color::PALETTES[2];
        let ctx = module_context_json(&reg, 0, "clock", p, 100, 30, 1234);
        assert_eq!(ctx["type"], "module_context");
        assert_eq!(ctx["action_id"], "clock");
        assert_eq!(ctx["cols"], 100);
        assert_eq!(ctx["rows"], 30);
        assert_eq!(ctx["time_ms"], 1234);
        assert_eq!(ctx["palette"]["name"], "熔岩");
        assert_eq!(
            ctx["palette"]["stops"].as_array().unwrap().len(),
            p.stops.len()
        );
        assert_eq!(ctx["theme"]["title"], "PHOSPHOR");
        assert_eq!(ctx["version"], crate::version::APP_VERSION);
        assert_eq!(ctx["version"], "0.3.3.0.0017");

        let k = key_event_json(&KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(k["type"], "key");
        assert_eq!(k["key"], "q");
        assert_eq!(k["ctrl"], false);
        let up = key_event_json(&KeyCode::Up, KeyModifiers::SHIFT);
        assert_eq!(up["key"], "up");
        assert_eq!(up["shift"], true);
        let f5 = key_event_json(&KeyCode::F(5), KeyModifiers::CONTROL);
        assert_eq!(f5["key"], "f5");
        assert_eq!(f5["ctrl"], true);
    }

    #[test]
    fn expand_all_lists_every_item() {
        let cats = builtin_categories();
        let rows = visible_rows(&cats, &vec![true; cats.len()]);
        let items = rows.iter().filter(|r| matches!(r, Row::Item(..))).count();
        let expected: usize = cats.iter().map(|c| c.items.len()).sum();
        assert_eq!(items, expected);
    }

    #[test]
    fn bar_line_right_aligns_when_it_fits() {
        let line = bar_line("left", "right", 20);
        assert_eq!(display_width(&line), 20);
        assert!(line.starts_with("left"));
        assert!(line.ends_with("right"));
    }

    #[test]
    fn bar_line_truncates_when_too_narrow() {
        let line = bar_line("这是一个很长的标题", "right", 10);
        assert_eq!(display_width(&line), 10);
        assert!(!line.contains("right"));
    }

    #[test]
    fn ambient_starfield_keeps_exact_width_and_outputs_stars() {
        fn strip_ansi(s: &str) -> String {
            let mut out = String::new();
            let mut it = s.chars();
            while let Some(ch) = it.next() {
                if ch == '\x1b' {
                    if it.next() == Some('[') {
                        for c in it.by_ref() {
                            if c == 'm' {
                                break;
                            }
                        }
                    }
                } else {
                    out.push(ch);
                }
            }
            out
        }
        let palette = &color::PALETTES[1];
        let mut star_total = 0usize;
        for y in 0..24 {
            let row = ambient_row(120, y, 3.7, palette.stops, 0.5);
            let plain = strip_ansi(&row);
            assert_eq!(display_width(&plain), 120, "row {y} width mismatch");
            assert!(plain.chars().all(|c| c == ' ' || "✦✧·+".contains(c)));
            star_total += plain.chars().filter(|c| *c != ' ').count();
        }
        assert!(star_total > 10, "starfield too sparse: {star_total}");
        // 音频能量高时整体更亮（至少某些星点颜色不同）
        let quiet = ambient_row(120, 4, 3.7, palette.stops, 0.0);
        let loud = ambient_row(120, 4, 3.7, palette.stops, 1.0);
        assert_ne!(quiet, loud);
    }

    #[test]
    fn draw_bar_and_side_rails_rendered_in_normal_and_loud_state() {
        let registry = Registry::empty();
        let cats = &registry.categories;
        let rows = visible_rows(cats, &[]);
        let expanded = vec![false; cats.len()];
        let palette = &color::PALETTES[2];
        let snap = AudioSnapshot {
            bands: [0.8; audio::BANDS],
            fine: [0.8; audio::FINE_BANDS],
            bars: [0.8; EQ_BARS],
            rms: 0.7,
            capturing: true,
        };
        let mut out = Vec::new();
        let toasts = ToastCenter::new();
        draw(
            &mut out,
            crate::startup::BANNER,
            palette,
            cats,
            &registry,
            &rows,
            &expanded,
            0,
            "",
            None,
            0.0,
            &LyricState::Idle,
            0,
            0,
            &snap,
            2.25,
            120,
            32,
            false,
            true,
            &toasts,
            None,
        )
        .unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("╔") && text.contains("╚"));
        assert!(text.contains("✦"), "side rails should draw sparkles");
        // 没有整屏清屏（避免闪烁），但仍覆盖了星尘区域
        assert!(!text.contains("\x1b[2J"));
    }

    #[test]
    fn login_screen_renders_fields_and_handles_small_windows() {
        let palette = &color::PALETTES[0];
        let dialog = LoginDialog::new(Some("player"));
        let mut out = Vec::new();
        draw_login_screen(
            &mut out,
            palette,
            "http://127.0.0.1:7878",
            &dialog,
            1.0,
            90,
            28,
            true,
        )
        .unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("账号中心"));
        assert!(text.contains("PHOSPHOR ID"));
        assert!(text.contains("用户名"));
        assert!(text.contains("密码"));
        assert!(text.contains("player"));
        // 登录界面不再暴露服务器真实地址
        assert!(!text.contains("127.0.0.1"));
        assert!(text.contains("服务器  已配置"));
        assert!(text.contains("F2"));
        assert!(!text.contains("••"), "空密码不应显示圆点");

        // 未配置服务器地址时给出配置提示
        let mut unconfigured = Vec::new();
        draw_login_screen(&mut unconfigured, palette, "", &dialog, 1.0, 90, 28, true).unwrap();
        let unconfigured_text = String::from_utf8_lossy(&unconfigured);
        assert!(unconfigured_text.contains("未配置"));
        assert!(unconfigured_text.contains("PHOSPHOR_SERVER_URL"));

        let mut tiny = Vec::new();
        draw_login_screen(&mut tiny, palette, "http://x", &dialog, 0.0, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));

        let mut register = dialog.clone();
        register.mode = AuthMode::Register;
        register.password = "secret".into();
        let mut out2 = Vec::new();
        draw_login_screen(&mut out2, palette, "http://x", &register, 2.0, 90, 28, false).unwrap();
        let text2 = String::from_utf8_lossy(&out2);
        assert!(text2.contains("[ 注册 ]"));
        assert!(text2.contains("••••••"));
    }

    #[test]
    fn marquee_short_text_is_padded_and_static() {
        let a = marquee_window("short", 10, 0.0);
        assert_eq!(display_width(&a), 10);
        assert!(a.starts_with("short"));
        let b = marquee_window("short", 10, 50.0);
        assert_eq!(a, b);
    }

    #[test]
    fn marquee_long_text_scrolls_within_width() {
        let text = "♪ 这是一首名字特别特别长的歌曲 - 某位歌手";
        let width = 12;
        assert!(display_width(text) > width);
        let first = marquee_window(text, width, 0.0);
        assert_eq!(display_width(&first), width);
        // 停留期内不动
        assert_eq!(first, marquee_window(text, width, 1.0));
        // 之后开始滚动，且始终占满窗口宽度
        let later = marquee_window(text, width, 3.0);
        assert_eq!(display_width(&later), width);
        assert_ne!(first, later);
    }

    #[test]
    fn slice_width_respects_wide_chars() {
        let s = slice_width("你好世界", 1, 4);
        assert_eq!(display_width(&s), 4);
        assert_eq!(s, " 好 ");
    }

    #[test]
    fn menu_scrolls_early_keeping_rows_below_selected_visible() {
        // 容量 8 行：选中第 6 行（第 7 行）时就开始上移，下方始终留出 2 行提示还有内容
        assert_eq!(menu_window_start(0, 20, 8), 0);
        assert_eq!(menu_window_start(5, 20, 8), 0);
        assert_eq!(menu_window_start(6, 20, 8), 1);
        assert_eq!(menu_window_start(7, 20, 8), 2);
        assert_eq!(menu_window_start(19, 20, 8), 12);
        // 列表装得下或不滚动时保持从第一行开始
        assert_eq!(menu_window_start(3, 5, 10), 0);
        assert_eq!(menu_window_start(3, 5, 0), 0);
    }

    #[test]
    fn draws_toast_and_popup_overlay_over_menu() {
        let registry = Registry::empty();
        let cats = &registry.categories;
        let rows = visible_rows(cats, &[]);
        let expanded = vec![false; cats.len()];
        let palette = &color::PALETTES[0];
        let snap = AudioSnapshot::default();
        let mut toasts = ToastCenter::new();
        toasts.push("配色已切换", "当前配色：熔岩", NoticeKind::Info, 0.0);
        let popup = Popup::new(
            "快捷键与帮助",
            vec!["C            切换配色方案".into(), "Q / Esc      退出 Phosphor".into()],
            NoticeKind::Info,
            0.0,
        );
        let mut out = Vec::new();
        draw(
            &mut out,
            crate::startup::BANNER,
            palette,
            cats,
            &registry,
            &rows,
            &expanded,
            0,
            "",
            None,
            0.0,
            &LyricState::Idle,
            0,
            0,
            &snap,
            0.5,
            100,
            32,
            true,
            false,
            &toasts,
            Some(&popup),
        )
        .unwrap();
        let text = String::from_utf8_lossy(&out);
        // 弹窗和 Toast 都在同一个同步更新块里，没有额外 EndSynchronizedUpdate
        assert_eq!(text.matches("\x1b[?2026h").count(), 1);
        assert_eq!(text.matches("\x1b[?2026l").count(), 1);
        assert!(text.contains("快捷键与帮助"));
        assert!(text.contains("Enter / Esc 关闭"));
        assert!(text.contains("配色已切换"));
        assert!(text.contains("当前配色：熔岩"));
    }

    #[test]
    fn draws_after_resize_and_in_tiny_window_without_overflow() {
        let registry = Registry::empty();
        let cats = &registry.categories;
        let rows = visible_rows(cats, &[]);
        let expanded = vec![false; cats.len()];
        let palette = &color::PALETTES[0];
        let snap = AudioSnapshot::default();
        for (cols, tty_rows) in [(10usize, 5usize), (44, 16), (60, 20), (80, 24), (160, 48)] {
            let mut out = Vec::new();
            let toasts = ToastCenter::new();
            draw(
                &mut out,
                crate::startup::BANNER,
                palette,
                cats,
                &registry,
                &rows,
                &expanded,
                0,
                "",
                None,
                0.0,
                &LyricState::Idle,
                0,
                0,
                &snap,
                0.5,
                cols,
                tty_rows,
                true,
                false,
                &toasts,
                None,
            )
            .unwrap();
            let text = String::from_utf8_lossy(&out);
            assert!(text.contains("\x1b[?2026h"), "missing sync start");
            assert!(text.contains("\x1b[?2026l"), "missing sync end");
            assert!(text.contains("\x1b[2J"), "resize redraw must clear screen first");
            if cols < 44 || tty_rows < 16 {
                assert!(text.contains("窗口太小"));
            } else {
                assert!(text.contains("PHOSPHOR"));
                assert!(text.contains("退出"));
            }
        }
    }

    #[test]
    #[ignore = "live probe：需要网易云带 --remote-debugging-port=9222 运行"]
    fn menu_live_netease_cdp_match_probe() {
        let smtc = smtc::Poller::start();
        let cdp = netease_cdp::ProgressPoller::start();
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut np: Option<NowPlaying> = None;
        let mut sample: Option<CdpProgress> = None;
        while Instant::now() < deadline {
            if let Some(v) = smtc.poll() {
                np = v;
            }
            if let Some(v) = cdp.poll() {
                sample = v;
            }
            if np.is_some() && sample.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let np = np.expect("SMTC 没有读到当前媒体会话");
        let sample = sample.expect("CDP 没有读到网易云进度");
        let is_netease = is_netease_app(&np.app, cdp.is_available());
        let matched = track_title_matches(&np.title, &sample.title);
        println!(
            "MENU LIVE: app=\"{}\" smtc_title=\"{}\" cdp_title=\"{}\" is_netease={} matched={} pos={}ms dur={}ms playing={}",
            np.app,
            np.title,
            sample.title,
            is_netease,
            matched,
            sample.current_position_ms(),
            sample.duration_ms,
            sample.playing
        );
        assert!(is_netease, "当前 SMTC 会话没有被识别为网易云");
        assert!(matched, "SMTC 歌名与 CDP 歌名没有匹配上");
    }
