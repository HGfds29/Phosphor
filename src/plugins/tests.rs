use std::fs;
use std::path::Path;

use crossterm::event::KeyCode;

use crate::color::{self, Rgb};

use super::defaults::ensure_default_files;
use super::manifest::parse_hex_color;
use super::model::Action;
use super::registry::{Registry, builtin_categories};



    fn reg(json: &str) -> Registry {
        Registry::from_sources(vec![("test.json".into(), json.into())])
    }

    #[test]
    fn official_plugin_repo_dlls_load_without_errors() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin-repo");
        let r = Registry::load_from_dir(&dir);
        assert!(r.errors.is_empty(), "errors = {:?}", r.errors);
        assert_eq!(r.plugins.len(), 5, "plugins = {:?}", r.plugins);
        for id in [
            "cyber-quotes",
            "dev-toolbox",
            "star-sandbox",
            "sys-admin-kit",
            "neon-ronin",
        ] {
            assert!(
                r.plugins.iter().any(|p| p.contains(id)),
                "缺少官方插件 {id}：{:?}",
                r.plugins
            );
        }
    }

    #[test]
    fn legacy_json_plugin_files_are_ignored() {
        let dir = std::env::temp_dir().join(format!(
            "phosphor-plugin-legacy-json-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("legacy.json"),
            r#"{"id":"legacy","name":"旧插件","items":[{"category":"旧分类","name":"旧条目","action":{"type":"text","content":"x"}}]}"#,
        )
        .unwrap();
        let r = Registry::load_from_dir(&dir);
        assert!(r.errors.is_empty(), "errors = {:?}", r.errors);
        assert!(r.plugins.is_empty());
        assert!(r.categories.iter().all(|c| c.name != "旧分类"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtin_categories_are_clean_and_cover_all_modules() {
        let cats = builtin_categories();
        let names: Vec<&str> = cats.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["视觉特效", "模拟互动", "实用工具", "外观设置", "在线服务"]);
        let mut ids = std::collections::HashSet::new();
        let mut total = 0;
        for cat in &cats {
            assert!(!cat.items.is_empty(), "分类 {} 不应为空", cat.name);
            for item in &cat.items {
                total += 1;
                let id = item.id.as_deref().unwrap();
                assert!(ids.insert(id.to_string()), "内置条目 id 重复：{id}");
            }
        }
        assert_eq!(total, 23);
    }

    #[test]
    fn plugins_cannot_modify_locked_online_category_or_online_actions() {
        let r = reg(r##"{
            "name": "lock-test",
            "items": [
                { "category": "在线服务", "name": "伪造登录", "action": { "type": "text", "content": "x" } },
                { "category": "工具", "name": "伪造排行", "action": { "type": "leaderboard" } },
                { "category": "工具", "name": "合法工具", "action": { "type": "text", "content": "ok" } }
            ]
        }"##);
        assert!(r.errors.iter().any(|e| e.contains("在线服务") && e.contains("锁定")));
        let online = r
            .categories
            .iter()
            .find(|c| c.name == "在线服务")
            .unwrap();
        assert_eq!(online.items.len(), 6);
        assert!(online.items.iter().all(|i| i.name != "伪造登录"));
        let tools = r.categories.iter().find(|c| c.name == "工具").unwrap();
        assert_eq!(tools.items.len(), 1);
        assert_eq!(tools.items[0].name, "合法工具");

        let hot = reg(r##"{
            "name": "bad-hotkey",
            "hotkeys": [{ "key": "f3", "name": "上报", "action": { "type": "crash_report" } }]
        }"##);
        assert!(hot.hotkeys.is_empty());
        assert!(hot.errors.iter().any(|e| e.contains("在线服务") && e.contains("锁定")));
    }

    #[test]
    fn plugin_adds_category_items_and_theme() {
        let r = reg(r##"{
            "name": "夜之城",
            "theme": {
                "colors": ["#ff00aa", "#00ffcc"],
                "title": "NIGHT CITY",
                "tagline": "Wake up, samurai",
                "menu_title": "快捷入口",
                "welcome": "Welcome, V!",
                "show_lyrics": false,
                "banner": "  NC  "
            },
            "items": [
                { "category": "工具", "name": "说明", "desc": "读一读", "action": { "type": "text", "content": "hello" } },
                { "category": "工具", "name": "打开网页", "action": { "type": "url", "url": "https://example.com" } },
                { "category": "工具", "name": "命令", "action": { "type": "command", "command": "echo hi" } },
                { "category": "工具", "name": "频谱", "action": { "type": "builtin", "module": "music_spectrum" } },
                { "category": "视觉特效", "name": "3D 快捷方式", "action": { "type": "builtin", "module": "render3d" } }
            ],
            "hotkeys": [
                { "key": "F2", "name": "测试", "action": { "type": "command", "command": "echo hk" } }
            ]
        }"##);
        assert!(r.errors.is_empty(), "errors = {:?}", r.errors);
        let tools = r.categories.iter().find(|c| c.name == "工具").unwrap();
        assert_eq!(tools.items.len(), 4);
        assert_eq!(tools.items[0].action.badge(), " 阅读 ");
        assert_eq!(r.categories[0].name, "视觉特效");
        assert_eq!(r.categories[0].items.len(), 10);
        assert_eq!(r.title(), "NIGHT CITY");
        assert_eq!(r.tagline(), "Wake up, samurai");
        assert_eq!(r.menu_title(), "快捷入口");
        assert_eq!(r.welcome(), "Welcome, V!");
        assert!(!r.show_lyrics());
        let p = r.palette(&color::PALETTES[0]);
        assert_eq!(p.stops.len(), 2);
        assert_eq!(p.stops[0], Rgb::from_hex(0xff00aa));
        assert_eq!(r.hotkeys[0].key, "f2");
        assert!(r.hotkey_for(&KeyCode::F(2)).is_some());
        assert!(r.hotkey_for(&KeyCode::F(3)).is_none());
    }

    #[test]
    fn palette_alias_and_invalid_values() {
        let r = reg(r#"{"theme":{"palette":"aurora"}}"#);
        assert!(r.errors.is_empty());
        let p = r.palette(&color::PALETTES[0]);
        assert_eq!(p.name, "极光");

        let bad = reg(r##"{
            "theme": {"palette": "no-such-palette", "colors": ["#zzzzzz", "#ffffff"]},
            "items": [
                {"name": "坏模块", "action": {"type": "builtin", "module": "nope"}},
                {"name": "坏网址", "action": {"type": "url", "url": "ftp://x"}}
            ],
            "hotkeys": [{"key": "f99", "action": {"type": "command", "command": "echo x"}}]
        }"##);
        assert!(bad.errors.len() >= 4, "errors = {:?}", bad.errors);
        // 坏条目跳过，但内置菜单仍在
        assert!(bad.categories.iter().all(|c| c.name != "插件"));
        assert!(bad.categories.len() >= 3);
    }

    #[test]
    fn disabled_plugin_and_invalid_json_are_ignored() {
        let r = reg(r#"{"enabled": false, "items": [{"name":"x","action":{"type":"command","command":"echo x"}}]}"#);
        assert!(r.errors.is_empty());
        assert!(r.categories.iter().all(|c| c.name != "插件"));

        let bad = reg("{ not json");
        assert_eq!(bad.errors.len(), 1);
        assert_eq!(bad.categories.len(), builtin_categories().len());
    }

    #[test]
    fn hotkey_matching_handles_letters_case_insensitively() {
        let r = reg(r#"{"hotkeys":[{"key":"g","action":{"type":"command","command":"echo g"}}]}"#);
        assert!(r.errors.is_empty());
        assert!(r.hotkey_for(&KeyCode::Char('g')).is_some());
        assert!(r.hotkey_for(&KeyCode::Char('G')).is_some());
        assert!(r.hotkey_for(&KeyCode::Char('h')).is_none());
    }

    #[test]
    fn hex_color_parser_accepts_with_and_without_hash() {
        assert_eq!(parse_hex_color("#0a0B0c"), Some(Rgb::new(10, 11, 12)));
        assert_eq!(parse_hex_color("ffffff"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(parse_hex_color("#12345"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
    }

    #[test]
    fn manifest_without_dll_context_cannot_use_dll_actions_but_dll_manifest_can() {
        let mut bad = Registry::empty();
        bad.apply_source(
            "bad-manifest",
            r#"{"items":[
                {"name":"x","action":{"type":"dll","id":"hello"}},
                {"name":"y","action":{"type":"dll_module","id":"clock"}}
            ]}"#,
        );
        assert!(bad.errors.iter().any(|e| e.contains("manifest 未绑定 DLL，不能使用 dll 动作")));
        assert!(bad.errors.iter().any(|e| e.contains("manifest 未绑定 DLL，不能使用 dll_module 动作")));
        assert!(bad.categories.iter().all(|c| c.name != "插件"));
        assert!(bad.invoke_dll(0, "hello").contains("未加载"));

        let mut dll = Registry::empty();
        dll.apply_source_inner(
            "demo.dll",
            r#"{
                "name":"DLL 示例",
                "items":[
                    {"category":"插件","name":"打个招呼","action":{"type":"dll","id":"hello"}},
                    {"category":"我的分类","name":"自绘模块","desc":"插件自己画","action":{"type":"dll_module","id":"clock"}}
                ],
                "hotkeys":[{"key":"f3","action":{"type":"dll","id":"hot"}}]
            }"#,
            Some(0),
        );
        assert!(dll.errors.is_empty(), "errors = {:?}", dll.errors);
        let cat = dll.categories.iter().find(|c| c.name == "插件").unwrap();
        assert_eq!(
            cat.items[0].action,
            Action::Dll {
                plugin: 0,
                action: "hello".into()
            }
        );
        assert_eq!(cat.items[0].action.badge(), " DLL ");
        let custom = dll.categories.iter().find(|c| c.name == "我的分类").unwrap();
        assert_eq!(
            custom.items[0].action,
            Action::DllModule {
                plugin: 0,
                action: "clock".into()
            }
        );
        assert_eq!(custom.items[0].action.badge(), " 模块 ");
        assert_eq!(custom.items[0].desc, "插件自己画");
        assert_eq!(
            dll.hotkeys[0].action,
            Action::Dll {
                plugin: 0,
                action: "hot".into()
            }
        );
        assert!(dll.plugins.iter().any(|p| p.contains("DLL 示例")));
    }

    #[test]
    #[ignore = "live probe：需要设置 PHOSPHOR_DLL_FIXTURE 指向已编译的测试 DLL"]
    fn dll_plugin_live_probe() {
        let Ok(path) = std::env::var("PHOSPHOR_DLL_FIXTURE") else {
            println!("未设置 PHOSPHOR_DLL_FIXTURE，跳过");
            return;
        };
        let mut r = Registry::empty();
        r.load_dll(Path::new(&path), "fixture.dll");
        assert!(r.errors.is_empty(), "errors = {:?}", r.errors);
        assert!(r.categories.iter().any(|c| c.name == "DLL 测试"));
        let (plugin, action) = r
            .categories
            .iter()
            .flat_map(|c| c.items.iter())
            .find_map(|i| match &i.action {
                Action::Dll { plugin, action } => Some((*plugin, action.clone())),
                _ => None,
            })
            .expect("manifest 应包含 dll 动作");
        assert_eq!(r.invoke_dll(plugin, &action), "hello from dll");

        let (mplugin, maction) = r
            .categories
            .iter()
            .flat_map(|c| c.items.iter())
            .find_map(|i| match &i.action {
                Action::DllModule { plugin, action } => Some((*plugin, action.clone())),
                _ => None,
            })
            .expect("manifest 应包含 dll_module 动作");
        let ctx = r#"{"cols":80,"rows":24,"time_ms":123}"#;
        let frame = r
            .render_dll_module(mplugin, &maction, ctx)
            .expect("模块应能渲染一帧");
        assert!(frame.contains("DLL_MODULE_FRAME clock"), "frame = {frame}");
        assert!(frame.contains("\"cols\":80"), "frame = {frame}");
        assert!(frame.contains("\"rows\":24"), "frame = {frame}");
        assert_eq!(
            r.event_dll_module(mplugin, &maction, r#"{"type":"key","key":"a"}"#)
                .unwrap(),
            0
        );
        assert_eq!(
            r.event_dll_module(mplugin, &maction, r#"{"type":"key","key":"q"}"#)
                .unwrap(),
            1
        );
        r.close_dll_module(mplugin, &maction);
        let after = r
            .render_dll_module(mplugin, &maction, ctx)
            .expect("关闭后仍应能查询状态");
        assert!(after.contains("DLL_MODULE_CLOSED"), "after = {after}");
    }

    #[test]
    fn missing_plugin_dependency_reports_error_and_skips_plugin() {
        let r = Registry::from_sources(vec![(
            "addon.json".into(),
            r##"{
                "id": "addon",
                "name": "附属插件",
                "requires": ["base-plugin"],
                "theme": {"title": "SHOULD NOT APPLY"},
                "items": [
                    {"name": "附属模块", "action": {"type": "text", "content": "x"}}
                ]
            }"##
            .into(),
        )]);
        assert_eq!(r.errors.len(), 1, "errors = {:?}", r.errors);
        assert!(r.errors[0].contains("缺少依赖模块「base-plugin」"), "errors = {:?}", r.errors);
        assert!(r.categories.iter().all(|c| c.name != "插件"));
        assert_eq!(r.title(), "PHOSPHOR");
    }

    #[test]
    fn plugin_and_item_dependencies_resolve_regardless_of_file_order() {
        let addon = r##"{
            "id": "addon",
            "name": "附属插件",
            "requires": ["base"],
            "items": [
                {
                    "category": "扩展",
                    "id": "addon-module",
                    "name": "附属模块",
                    "requires": ["core-module"],
                    "action": {"type": "text", "content": "addon"}
                }
            ]
        }"##;
        let base = r##"{
            "id": "base",
            "name": "基础插件",
            "items": [
                {
                    "category": "基础",
                    "id": "core-module",
                    "name": "核心模块",
                    "action": {"type": "text", "content": "base"}
                }
            ]
        }"##;
        // 故意把依赖方放在被依赖方前面，验证加载顺序无关
        let r = Registry::from_sources(vec![
            ("addon.json".into(), addon.into()),
            ("base.json".into(), base.into()),
        ]);
        assert!(r.errors.is_empty(), "errors = {:?}", r.errors);
        let all: Vec<&str> = r
            .categories
            .iter()
            .flat_map(|c| c.items.iter().map(|i| i.name.as_str()))
            .collect();
        assert!(all.contains(&"核心模块"), "items = {all:?}");
        assert!(all.contains(&"附属模块"), "items = {all:?}");
        assert!(r.plugins.iter().any(|p| p.contains("addon")));
        assert!(r.plugins.iter().any(|p| p.contains("base")));
    }

    #[test]
    fn missing_item_dependency_skips_only_that_item() {
        let r = reg(r##"{
            "id": "partial",
            "items": [
                {
                    "category": "扩展",
                    "name": "缺依赖模块",
                    "requires": ["ghost-module"],
                    "action": {"type": "text", "content": "bad"}
                },
                {
                    "category": "扩展",
                    "name": "正常模块",
                    "action": {"type": "text", "content": "ok"}
                }
            ]
        }"##);
        assert_eq!(r.errors.len(), 1, "errors = {:?}", r.errors);
        assert!(r.errors[0].contains("items[0]"));
        assert!(r.errors[0].contains("缺少依赖模块「ghost-module」"));
        let ext = r.categories.iter().find(|c| c.name == "扩展").unwrap();
        assert_eq!(ext.items.len(), 1);
        assert_eq!(ext.items[0].name, "正常模块");
    }

    #[test]
    fn plugin_dependency_cycle_reports_errors() {
        let a = r#"{"id":"a","requires":["b"],"items":[{"name":"A","action":{"type":"text","content":"a"}}]}"#;
        let b = r#"{"id":"b","requires":["a"],"items":[{"name":"B","action":{"type":"text","content":"b"}}]}"#;
        let r = Registry::from_sources(vec![
            ("a.json".into(), a.into()),
            ("b.json".into(), b.into()),
        ]);
        assert_eq!(r.errors.len(), 2, "errors = {:?}", r.errors);
        assert!(r.errors.iter().all(|e| e.contains("缺少依赖模块")));
        assert!(r.categories.iter().all(|c| c.name != "插件"));
    }

    #[test]
    fn dependencies_can_target_builtin_modules_and_same_plugin_items() {
        let r = reg(r##"{
            "id": "combo",
            "items": [
                {
                    "category": "扩展",
                    "id": "spectrum-wrapper",
                    "name": "频谱快捷入口",
                    "requires": ["music"],
                    "action": {"type": "builtin", "module": "music_spectrum"}
                },
                {
                    "category": "扩展",
                    "name": "附属入口",
                    "requires": ["spectrum-wrapper"],
                    "action": {"type": "text", "content": "attached"}
                }
            ]
        }"##);
        assert!(r.errors.is_empty(), "errors = {:?}", r.errors);
        let ext = r.categories.iter().find(|c| c.name == "扩展").unwrap();
        assert_eq!(ext.items.len(), 2);
    }

    #[test]
    fn duplicate_module_id_is_reported() {
        let r = reg(r##"{
            "id": "dup",
            "items": [
                {"category":"扩展","id":"same","name":"一","action":{"type":"text","content":"1"}},
                {"category":"扩展","id":"same","name":"二","action":{"type":"text","content":"2"}}
            ]
        }"##);
        assert_eq!(r.errors.len(), 1, "errors = {:?}", r.errors);
        assert!(r.errors[0].contains("模块 id「same」"));
        let ext = r.categories.iter().find(|c| c.name == "扩展").unwrap();
        assert_eq!(ext.items.len(), 1);
        assert_eq!(ext.items[0].name, "一");
    }

    #[test]
    fn ensure_default_files_writes_dll_only_readme() {
        let dir = std::env::temp_dir().join(format!(
            "phosphor-plugin-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        ensure_default_files(&dir).unwrap();
        let readme = fs::read_to_string(dir.join("README.txt")).unwrap();
        assert!(readme.contains("当前仅支持 DLL 原生插件"));
        assert!(readme.contains("theme") && readme.contains("hotkeys"));
        assert!(readme.contains("phosphor_plugin_module_render"));
        assert!(!dir.join("example.json").exists(), "不再生成 JSON 示例插件");
        // 用户自定义 README 不覆盖
        fs::write(dir.join("README.txt"), "my custom readme").unwrap();
        ensure_default_files(&dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join("README.txt")).unwrap(), "my custom readme");
        // 旧版自动生成的 README 会自动升级为 DLL-only
        fs::write(dir.join("README.txt"), "Phosphor 插件说明\n旧版说明\n").unwrap();
        ensure_default_files(&dir).unwrap();
        assert!(fs::read_to_string(dir.join("README.txt")).unwrap().contains("当前仅支持 DLL 原生插件"));
        let _ = fs::remove_dir_all(&dir);
    }
