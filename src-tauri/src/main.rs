// PSAI 客服 · 桌面客户端（Tauri v2 轻量壳）
//
// 设计要点：
//   1) 不内置业务代码，只加载服务端入口 URL（编译期写死）。
//   2) 导航白名单：壳内任何导航只放行自有域名，其它一律交给系统浏览器。
//   3) 托盘常驻；关闭窗口不退出，点托盘「打开主界面」恢复。
//   4) 加固：注入脚本做「崩溃上报 + 白屏错误页 + 一键重试」；Rust 侧 panic 落盘下次启动上报。
//   5) 自动更新：启动时拉取我们服务器的 latest.json，有更新自动下载、安装并重启。
//
// 更新服务端 = 更新所有客户端；只有「壳功能」变更才需要重新打包。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;

use std::io::Write as _;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_updater::UpdaterExt;

/// 注入到每个页面的加固脚本：JS 崩溃上报 + 白屏错误页 + 一键重试。
/// 占位符 `__APP_URL__` / `__CRASH_URL__` / `__RUST_PANIC__` 在运行期替换。
const HARDEN_JS: &str = r##"
(function () {
  var APP_URL = "__APP_URL__";
  var CRASH_URL = "__CRASH_URL__";
  var RUST_PANIC = __RUST_PANIC__;

  // 上报崩溃（优先 sendBeacon，页面关闭也能发出）
  function report(kind, msg, stack) {
    try {
      var payload = JSON.stringify({
        kind: kind,
        msg: String(msg || '').slice(0, 1000),
        stack: String(stack || '').slice(0, 4000),
        page: location.href,
        ua: navigator.userAgent,
        ts: Date.now()
      });
      if (navigator.sendBeacon) {
        navigator.sendBeacon(CRASH_URL, new Blob([payload], { type: 'application/json' }));
      } else {
        fetch(CRASH_URL, {
          method: 'POST',
          keepalive: true,
          headers: { 'Content-Type': 'application/json' },
          body: payload
        });
      }
    } catch (e) {}
  }

  // 上次进程崩溃（Rust 侧 panic）的遗留记录，启动后补报一次
  if (RUST_PANIC) { report('rust_panic', RUST_PANIC, ''); }

  window.addEventListener('error', function (e) {
    if (e && e.message) report('js_error', e.message, e.error && e.error.stack);
  }, true);

  window.addEventListener('unhandledrejection', function (e) {
    var r = e && e.reason;
    report('promise', (r && (r.message || r)) || 'unhandledrejection', r && r.stack);
  });

  // 错误页 + 一键重试
  function showRetry() {
    if (document.getElementById('__psai_retry')) return;
    var d = document.createElement('div');
    d.id = '__psai_retry';
    d.setAttribute('style', 'position:fixed;inset:0;z-index:2147483647;background:#0f172a;color:#e2e8f0;'
      + 'font:14px/1.7 -apple-system,"Microsoft YaHei",sans-serif;display:flex;align-items:center;justify-content:center;text-align:center');
    d.innerHTML = '<div style="max-width:420px;padding:28px">'
      + '<div style="font-size:46px;margin-bottom:10px">:(</div>'
      + '<div style="font-size:18px;font-weight:600;margin-bottom:8px">页面加载失败</div>'
      + '<div style="color:#94a3b8;margin-bottom:20px">网络似乎不太稳定，请检查网络后重试。</div>'
      + '<button id="__psai_retry_btn" style="cursor:pointer;border:0;border-radius:10px;padding:11px 26px;font-size:15px;background:#2563eb;color:#fff">重新加载</button>'
      + '<div style="color:#64748b;font-size:12px;margin-top:14px">若一直失败，请稍后再试或联系管理员</div>'
      + '</div>';
    (document.body || document.documentElement).appendChild(d);
    var btn = document.getElementById('__psai_retry_btn');
    if (btn) btn.onclick = function () { location.href = APP_URL; };
  }

  // 白屏兜底：加载完成数秒后正文仍为空 —— 视为打开失败，给出重试页
  window.addEventListener('load', function () {
    setTimeout(function () {
      try {
        var b = document.body;
        var text = b ? (b.innerText || '').replace(/\s+/g, '') : '';
        var nodes = b ? b.children.length : 0;
        if (!document.getElementById('__psai_retry') && text.length === 0 && nodes === 0) {
          showRetry();
        }
      } catch (e) {}
    }, 5000);
  });

  window.addEventListener('offline', showRetry);
})();
"##;

/// Rust 侧崩溃日志落盘路径（panic 记录，下次启动上报后删除）。
fn panic_log_path() -> std::path::PathBuf {
    std::env::temp_dir().join("psai-desktop-panic.log")
}

/// 安装 panic 钩子：把崩溃信息写入临时文件，下次启动上报到我们的接口。
/// （release 下 `panic = "abort"`，只能在 abort 前落盘。）
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = format!("{}\n", info);
        if let Ok(mut f) = std::fs::File::create(panic_log_path()) {
            let _ = f.write_all(msg.as_bytes());
        }
        default_hook(info);
    }));
}

/// 读取并清空上次的崩溃记录（若无则返回空串）。
fn take_pending_panic() -> String {
    match std::fs::read_to_string(panic_log_path()) {
        Ok(s) if !s.trim().is_empty() => {
            let _ = std::fs::remove_file(panic_log_path());
            s
        }
        _ => String::new(),
    }
}

/// 用系统默认浏览器打开外部链接（绝不在壳内打开第三方页面）。
fn open_external(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

fn focus_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn main() {
    install_panic_hook();

    let url_str = config::app_url();
    let allow = config::allow_hosts();

    tauri::Builder::default()
        // 单实例：再次启动时聚焦已有窗口，而不是开第二个
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            focus_main(app);
        }))
        .plugin(tauri_plugin_notification::init())
        // 自动更新（签名强制校验，endpoints/pubkey 见 tauri.conf.json）
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            // 组装注入脚本（带上上次进程崩溃记录）
            let pending = take_pending_panic();
            let pending_json =
                serde_json::to_string(&pending).unwrap_or_else(|_| "\"\"".to_string());
            let crash_url = config::crash_url();
            let script = HARDEN_JS
                .replace("__APP_URL__", url_str.as_str())
                .replace("__CRASH_URL__", crash_url.as_str())
                .replace("__RUST_PANIC__", pending_json.as_str());

            let url = url_str.parse().expect("PSAI_APP_URL 不是合法 URL");

            let allow_nav = allow.clone();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title(config::APP_TITLE)
                .inner_size(1280.0, 860.0)
                .min_inner_size(960.0, 640.0)
                .resizable(true)
                .initialization_script(script)
                .on_navigation(move |nav| {
                    // 白名单放行；否则拒绝并交系统浏览器
                    if config::host_allowed(nav.host_str().unwrap_or(""), &allow_nav) {
                        true
                    } else {
                        open_external(nav.as_str());
                        false
                    }
                })
                .build()?;

            // 托盘：打开主界面 / 重新加载 / 退出
            let show_i = MenuItem::with_id(app, "show", "打开主界面", true, None::<&str>)?;
            let reload_i = MenuItem::with_id(app, "reload", "重新加载页面", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &reload_i, &quit_i])?;
            let mut tray = TrayIconBuilder::new();
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            let _tray = tray
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(|app, ev| match ev.id().as_ref() {
                    "show" => focus_main(app),
                    "reload" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.eval("location.reload()");
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            // 启动即检查更新：拉我们服务器的 latest.json，有更新自动下载安装并重启
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(updater) = handle.updater() {
                    if let Ok(Some(update)) = updater.check().await {
                        if update
                            .download_and_install(
                                |_chunk: usize, _total: Option<u64>| {},
                                || {},
                            )
                            .await
                            .is_ok()
                        {
                            handle.restart();
                        }
                    }
                }
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("运行 PSAI 桌面客户端失败");
}
