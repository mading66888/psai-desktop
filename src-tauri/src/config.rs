//! 编译期注入的入口配置。
//!
//! 入口 URL 与允许域名在 **编译期** 写死（见 build 时的环境变量），运行期不可修改，
//! 从而杜绝「客户端被改成打开别人网页」。改这些值需要重新打包。

/// 窗口标题。
pub const APP_TITLE: &str = "PSAI 客服";

/// 入口 URL：唯一加载地址。默认正式客户端专用入口（不暴露后台隐蔽路径）。
pub fn app_url() -> String {
    option_env!("PSAI_APP_URL")
        .unwrap_or("https://dw.yingxinkf.org/client")
        .trim()
        .to_string()
}

/// 允许在壳内导航的域名白名单（含其子域）。其它一律交给系统浏览器打开。
pub fn allow_hosts() -> Vec<String> {
    option_env!("PSAI_ALLOW_HOSTS")
        .unwrap_or("dw.yingxinkf.org,dw.56kf.org,yingxinkf.org,56kf.org,kefu009.com,56kefu.com")
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// host 是否命中白名单（精确或子域）。
pub fn host_allowed(host: &str, allow: &[String]) -> bool {
    let h = host.trim().to_lowercase();
    if h.is_empty() {
        return false;
    }
    allow
        .iter()
        .any(|d| h == *d || h.ends_with(&format!(".{}", d)))
}

/// 崩溃上报接口（我们自己的服务器）。前端 JS 异常 / 白屏 / Rust panic 都发到这里。
pub fn crash_url() -> String {
    option_env!("PSAI_CRASH_URL")
        .unwrap_or("https://dw.yingxinkf.org/api/crash")
        .trim()
        .to_string()
}
