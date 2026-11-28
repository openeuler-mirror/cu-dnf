//! Logging initialization

use tracing_subscriber::EnvFilter;

/// 初始化日志系统
pub fn init_logging(verbose: u8, quiet: bool) {
    if quiet {
        // 静默模式，不输出任何日志
        return;
    }

    let level = match verbose {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_thread_ids(false)
        .with_file(false)
        .with_line_number(false)
        .init();
}
