//! 通过真实 Windows LoadLibrary 加载编译出的 DLL，验证 ABI 导出、manifest 与全屏渲染/事件循环。

use std::ffi::{CStr, CString, c_char};
use std::path::PathBuf;

use libloading::{Library, Symbol};

type AbiFn = unsafe extern "C" fn() -> u32;
type ManifestFn = unsafe extern "C" fn() -> *const c_char;
type InvokeFn = unsafe extern "C" fn(*const c_char) -> *const c_char;
type RenderFn = unsafe extern "C" fn(*const c_char, *const c_char) -> *const c_char;
type EventFn = unsafe extern "C" fn(*const c_char, *const c_char) -> i32;
type CloseFn = unsafe extern "C" fn(*const c_char);

fn dll_path() -> PathBuf {
    if let Ok(p) = std::env::var("STAR_SANDBOX_DLL") {
        return PathBuf::from(p);
    }
    // target/debug/deps/xxx.exe -> target/debug/star_sandbox.dll
    let mut p = std::env::current_exe().unwrap();
    p.pop(); // deps
    p.pop(); // debug/release
    p.push("star_sandbox.dll");
    p
}

#[test]
fn dll_exports_and_modules_work_end_to_end() {
    let path = dll_path();
    assert!(path.exists(), "找不到编译产物：{}", path.display());

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[0..2], b"MZ", "DLL 必须带 MZ 头");
    assert!(bytes.len() < 20 * 1024 * 1024, "DLL 超过 20 MB 限制");

    unsafe {
        let lib = Library::new(&path).expect("LoadLibrary 加载失败");
        let abi: Symbol<AbiFn> = lib.get(b"phosphor_plugin_abi_version\0").unwrap();
        assert_eq!(abi(), 1);

        let manifest_fn: Symbol<ManifestFn> =
            lib.get(b"phosphor_plugin_manifest\0").unwrap();
        let mptr = manifest_fn();
        assert!(!mptr.is_null());
        let mtext = CStr::from_ptr(mptr).to_str().unwrap().to_owned();
        // 多次调用返回同一稳定指针（进程生命周期有效）
        assert_eq!(manifest_fn(), mptr);
        let manifest: serde_json::Value = serde_json::from_str(&mtext).unwrap();
        assert_eq!(manifest["schema"], 1);
        assert_eq!(manifest["id"], "star-sandbox");
        assert_eq!(manifest["version"], "1.0.0");

        // 校验 manifest 动作只用合法的 dll / dll_module 类型
        for item in manifest["items"].as_array().unwrap() {
            let cat = item["category"].as_str().unwrap();
            assert_ne!(cat, "在线服务");
            let ty = item["action"]["type"].as_str().unwrap();
            assert!(ty == "dll" || ty == "dll_module");
        }

        let invoke: Symbol<InvokeFn> = lib.get(b"phosphor_plugin_invoke\0").unwrap();
        let about_id = CString::new("about").unwrap();
        let r = invoke(about_id.as_ptr());
        assert!(!r.is_null());
        let msg = CStr::from_ptr(r).to_str().unwrap().to_string();
        assert!(msg.contains("星沙锻造场"));

        let render: Symbol<RenderFn> =
            lib.get(b"phosphor_plugin_module_render\0").unwrap();
        let event: Symbol<EventFn> =
            lib.get(b"phosphor_plugin_module_event\0").unwrap();
        let close: Symbol<CloseFn> =
            lib.get(b"phosphor_plugin_module_close\0").unwrap();

        let ctx = serde_json::json!({
            "type": "module_context",
            "action_id": "galaxy",
            "plugin": "star_sandbox.dll",
            "version": "0.3.3.0.0017",
            "cols": 120,
            "rows": 32,
            "time_ms": 1000,
            "palette": { "name": "测试极光", "stops": [[0,245,212],[0,187,249],[155,93,229]] },
            "theme": {}
        });
        let ctx_c = CString::new(ctx.to_string()).unwrap();

        for module in ["galaxy", "gravity"] {
            let id_c = CString::new(module).unwrap();
            let mut last_len = 0usize;
            for frame in 0..60u64 {
                let ctx_frame = serde_json::json!({
                    "cols": 120, "rows": 32, "time_ms": 1000 + frame * 33,
                    "palette": { "name": "测试极光", "stops": [[0,245,212],[155,93,229]] }
                });
                let ctx_s = CString::new(ctx_frame.to_string()).unwrap();
                let ptr = render(id_c.as_ptr(), ctx_s.as_ptr());
                assert!(!ptr.is_null(), "{module} 第 {frame} 帧返回 NULL");
                let s = CStr::from_ptr(ptr).to_str().unwrap();
                assert!(s.contains("\x1b["), "{module} 帧缺少 ANSI 定位");
                assert!(!s.contains('\n'), "{module} 帧不应包含裸换行（防滚动）");
                last_len = s.len();
            }
            assert!(last_len > 5000, "{module} 画面内容过短");

            // 模拟用户按键序列
            let keys = [
                ("left", false), ("right", true), ("up", false), ("down", false),
                (" ", false), ("c", false), ("g", false), ("+", false), ("-", false),
                ("b", false), ("n", false), ("t", false), ("p", false), ("p", false),
                ("r", false), ("a", false),
            ];
            for (k, shift) in keys {
                let ev = serde_json::json!({
                    "type": "key", "key": k, "ctrl": false, "shift": shift, "alt": false
                });
                let ev_c = CString::new(ev.to_string()).unwrap();
                let code = event(id_c.as_ptr(), ev_c.as_ptr());
                assert_eq!(code, 0, "{module} 普通按键 {k} 不应退出模块");
                let ptr = render(id_c.as_ptr(), ctx_c.as_ptr());
                assert!(!ptr.is_null());
            }

            // resize 事件与 q 退出
            let resize_c = CString::new(r#"{"type":"resize","cols":80,"rows":24}"#).unwrap();
            assert_eq!(event(id_c.as_ptr(), resize_c.as_ptr()), 0);
            let q_c = CString::new(r#"{"type":"key","key":"q","ctrl":false,"shift":false,"alt":false}"#).unwrap();
            assert_ne!(event(id_c.as_ptr(), q_c.as_ptr()), 0, "Q 应退出模块");

            // 空指针入参也不能 panic 跨边界
            assert_eq!(event(id_c.as_ptr(), std::ptr::null()), 0);
            close(id_c.as_ptr());
        }

        // 未知 action_id 返回非空文本而非 NULL，不 panic
        let bad_id = CString::new("nonexistent").unwrap();
        let p = render(bad_id.as_ptr(), ctx_c.as_ptr());
        assert!(!p.is_null());

        // 让其余指针变量被使用，避免告警
        let _ = ctx_c.as_ptr();
    }
}
