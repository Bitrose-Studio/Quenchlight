//! Quenchlight desktop entry point.
//!
//! `quenchlight [folder] [file...]`: a folder argument opens that project
//! (the first one, if several are given); file arguments open in editor tabs.

use std::path::PathBuf;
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

    let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .partition(|path| path.is_dir());
    if folders.len() > 1 {
        tracing::warn!("several folders given; opening only the first");
    }
    let project = folders
        .into_iter()
        .next()
        .map(|folder| std::path::absolute(&folder).unwrap_or(folder));

    quenchlight_ui::run(quenchlight_ui::LaunchInfo {
        started,
        version: quenchlight_app::VERSION,
        files,
        project,
    });
}
