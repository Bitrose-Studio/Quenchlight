//! GPUI workbench shell and reusable UI components.
//!
//! GPUI (through GPUI Kit) is used only inside this crate, so the UI framework
//! can be replaced without touching the rest of the workspace.

mod code_editor;
mod language_hub;
mod layout_store;
mod panels;
mod project_hub;
mod project_panels;
mod workbench;

use std::time::Instant;

use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext as _, WindowBounds, WindowOptions, px, size};

pub use layout_store::LayoutStore;

/// What the application tells the UI at launch.
#[derive(Debug, Clone)]
pub struct LaunchInfo {
    /// When the process started, for startup timing.
    pub started: Instant,
    /// The application version shown in the UI.
    pub version: &'static str,
    /// Files to open in editor tabs, from the command line.
    pub files: Vec<std::path::PathBuf>,
    /// The project folder to open, from the command line.
    pub project: Option<std::path::PathBuf>,
}

/// Open the main window and run the UI event loop until the app quits.
pub fn run(info: LaunchInfo) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets::new(""))
        .run(move |cx| {
            gpui_kit::init(cx);
            // IDEs default to a dark theme; a theme setting arrives with quenchlight-settings.
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            panels::register(cx);
            code_editor::init(cx);
            language_hub::LanguageHub::init(cx);
            project_hub::ProjectHub::init(info.project.clone(), cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(800.)), cx)),
                // The workbench draws its own title bar. On Linux, ask for
                // client-side decorations so X11 window managers do not add a
                // second, system title bar above it (Wayland already does this).
                #[cfg(target_os = "linux")]
                window_decorations: Some(gpui_kit::WindowDecorations::Client),
                ..TitleBar::window_options()
            };
            let opened = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    workbench::Workbench::new(info, LayoutStore::default_location(), window, cx)
                })
            });
            if let Err(err) = opened {
                tracing::error!(%err, "failed to open the main window");
                cx.quit();
                return;
            }

            // Closing the last window quits, on every platform.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
