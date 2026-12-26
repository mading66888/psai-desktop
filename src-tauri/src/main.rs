// PSAI 客服 · 桌面客户端（Tauri v2 轻量壳）
//
// 设计要点：
//   1) 不内置业务代码，只加载服务端入口 URL（编译期写死）。
//   2) 导航白名单：壳内任何导航只放行自有域名，其它一律交给系统浏览器。
//   3) 托盘常驻；关闭窗口不退出，点托盘「打开主界面」恢复。
//
// 更新服务端 = 更新所有客户端；只有「壳功能」变更才需要重新打包。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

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
    let url_str = config::app_url();
    let allow = config::allow_hosts();

    tauri::Builder::default()
        // 单实例：再次启动时聚焦已有窗口，而不是开第二个
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            focus_main(app);
        }))
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            let url = url_str.parse().expect("PSAI_APP_URL 不是合法 URL");

            let allow_nav = allow.clone();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title(config::APP_TITLE)
                .inner_size(1280.0, 860.0)
                .min_inner_size(960.0, 640.0)
                .resizable(true)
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

            // 托盘：打开主界面 / 退出
            let show_i = MenuItem::with_id(app, "show", "打开主界面", true, None::<&str>)?;
            let quit_i = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;
            let _tray = TrayIconBuilder::new()
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(|app, ev| match ev.id().as_ref() {
                    "show" => focus_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("运行 PSAI 桌面客户端失败");
}
