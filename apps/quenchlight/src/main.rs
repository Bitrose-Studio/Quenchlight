//! Quenchlight desktop entry point.

use std::time::Instant;

fn main() {
    let started = Instant::now();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    tracing::info!(version = quenchlight_app::VERSION, "starting Quenchlight");

    quenchlight_ui::run(quenchlight_ui::LaunchInfo {
        started,
        version: quenchlight_app::VERSION,
        files: std::env::args_os().skip(1).map(Into::into).collect(),
    });
}
