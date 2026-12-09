//! The main window: title bar with toolbar, dock area and status bar.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{
    DockArea, DockEvent, DockLayout, DockPlacement, DockSkin, PanelStyle, panel_handle,
};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, TitleBar, h_flex, v_flex,
};
use gpui_kit::{
    App, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Task, Window, div, px,
};

use crate::LaunchInfo;
use crate::language_hub::{HubEvent, LanguageHub};
use crate::layout_store::{LAYOUT_VERSION, LayoutStore};
use crate::panels::{EditorPanel, ToolKind, ToolPanel};
use crate::project_hub::ProjectHub;

/// How long the layout must be unchanged before it is written to disk.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

pub struct Workbench {
    info: LaunchInfo,
    dock: Entity<DockArea>,
    hub: Option<Entity<LanguageHub>>,
    projects: Option<Entity<ProjectHub>>,
    store: LayoutStore,
    pending_save: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Workbench {
    pub fn new(
        info: LaunchInfo,
        store: LayoutStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (dock, skin) = DockSkin::dock_area("workbench", Some(LAYOUT_VERSION), window, cx);
        skin.set_panel_style(PanelStyle::TabBar, cx);

        let restored = match store.load() {
            Some(state) => match dock.update(cx, |area, cx| area.load(state, window, cx)) {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(%err, "saved layout could not be applied; using the default");
                    false
                }
            },
            None => false,
        };
        if !restored {
            dock.update(cx, |area, cx| default_layout(area, window, cx));
        }
        for file in &info.files {
            let panel = panel_handle(EditorPanel::new(
                file.to_string_lossy().into_owned(),
                window,
                cx,
            ));
            dock.update(cx, |area, cx| {
                area.add_panel_view(panel, DockPlacement::Center, None, window, cx);
            });
        }
        tracing::info!(
            restored,
            path = ?store.path(),
            elapsed_ms = info.started.elapsed().as_millis(),
            "workbench built"
        );

        let subscription = cx.subscribe_in(&dock, window, |this, _, event: &DockEvent, _, cx| {
            if matches!(event, DockEvent::LayoutChanged) {
                this.schedule_save(cx);
            }
        });

        // Startup timing: the first frame is when the window becomes usable.
        let started = info.started;
        window.on_next_frame(move |_, _| {
            tracing::info!(
                elapsed_ms = started.elapsed().as_millis(),
                "first frame presented"
            );
        });

        let hub = LanguageHub::global(cx);
        let mut subscriptions = vec![subscription];
        let projects = ProjectHub::global(cx);
        if let Some(projects) = &projects {
            subscriptions.push(cx.observe(projects, |_, _, cx| cx.notify()));
        }
        if let Some(hub) = &hub {
            subscriptions.push(cx.observe(hub, |_, _, cx| cx.notify()));
            subscriptions.push(cx.subscribe_in(
                hub,
                window,
                |this, _, event: &HubEvent, window, cx| {
                    if let HubEvent::Open { path, range } = event {
                        this.open_location(path, range.clone(), window, cx);
                    }
                },
            ));
        }

        // Write any pending change before the window goes away, and stop the
        // language servers and any running task.
        window.on_window_should_close(cx, {
            let dock = dock.clone();
            let store = store.clone();
            let hub = hub.clone();
            let projects = projects.clone();
            move |_, cx| {
                save_layout(&dock, &store, cx);
                if let Some(hub) = &hub {
                    hub.update(cx, |hub, _| hub.stop_all());
                }
                if let Some(projects) = &projects {
                    projects.update(cx, |projects, _| projects.cancel());
                }
                true
            }
        });

        Self {
            info,
            dock,
            hub,
            projects,
            store,
            pending_save: None,
            _subscriptions: subscriptions,
        }
    }

    /// Show `range` in `path`: in its tab if it is open, otherwise in a new one.
    fn open_location(
        &mut self,
        path: &std::path::Path,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .hub
            .as_ref()
            .and_then(|hub| hub.read(cx).find_editor(path));
        let panel = match existing {
            Some(panel) => panel,
            None => EditorPanel::new(path.to_string_lossy().into_owned(), window, cx),
        };
        let handle = panel_handle(panel.clone());
        let id = handle.panel_id(cx);
        self.dock.update(cx, |area, cx| {
            if area.panel(id).is_some() {
                area.select_panel(id, window, cx);
            } else {
                area.add_panel_view(handle, DockPlacement::Center, None, window, cx);
            }
        });
        let view = panel.read(cx).view().clone();
        view.update(cx, |view, cx| view.reveal(range, cx));
        window.focus(&view.focus_handle(cx), cx);
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        // Replacing the task cancels the previous one, so only the last change
        // in a burst (for example a drag-resize) is written.
        self.pending_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                this.pending_save = None;
                save_layout(&this.dock, &this.store, cx);
            });
        }));
    }

    fn toggle_dock(
        &mut self,
        placement: DockPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dock
            .update(cx, |area, cx| area.toggle_dock(placement, window, cx));
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = |id: &'static str, label: &'static str, placement: DockPlacement| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .tooltip(format!(
                    "Show or hide the {} tool area",
                    label.to_lowercase()
                ))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.toggle_dock(placement, window, cx)),
                )
        };
        // Run and Debug are visual placeholders until Phase 3.
        let action = |id: &'static str, label: &'static str| {
            Button::new(id).ghost().xsmall().label(label).disabled(true)
        };
        let build = match &self.projects {
            Some(hub) => {
                let state = hub.read(cx);
                let task = state.default_build().cloned();
                let tooltip = match (&task, state.running_label()) {
                    (_, Some(running)) => format!("Running: {running}"),
                    (Some(task), None) => task.label.clone(),
                    (None, None) => "No project with a build task is open".to_owned(),
                };
                let enabled = task.is_some() && !state.is_running();
                let hub = hub.clone();
                Button::new("build")
                    .ghost()
                    .xsmall()
                    .label("Build")
                    .tooltip(tooltip)
                    .disabled(!enabled)
                    .on_click(move |_, _, cx| {
                        if let Some(task) = &task {
                            hub.update(cx, |hub, cx| hub.run(task, cx));
                        }
                    })
            }
            None => action("build", "Build"),
        };
        // `occlude` keeps the title bar's drag area out of the hit test under
        // the toolbar. Without it, Windows answers a press on a button as a
        // caption hit: the window moves and the button never gets the click.
        h_flex()
            .occlude()
            .gap_1()
            .child(build)
            .child(action("run", "Run"))
            .child(action("debug", "Debug"))
            .child(div().w(px(12.)))
            .child(toggle("toggle-left", "Left", DockPlacement::Left))
            .child(toggle("toggle-bottom", "Bottom", DockPlacement::Bottom))
            .child(toggle("toggle-right", "Right", DockPlacement::Right))
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (background, foreground) = (theme.background, theme.foreground);
        let status = self
            .hub
            .as_ref()
            .map(|hub| hub.read(cx).status_line())
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| "No language servers running".to_owned());
        let toolbar = self.toolbar(cx);
        v_flex()
            .size_full()
            .bg(background)
            .text_color(foreground)
            .child(
                TitleBar::new().child(
                    h_flex()
                        .w_full()
                        .pr_2()
                        .justify_between()
                        .child(div().text_sm().child("Quenchlight"))
                        .child(toolbar),
                ),
            )
            .child(div().flex_1().min_h_0().child(self.dock.clone()))
            .child(StatusBar::new().left(div().text_xs().child(status)).right(
                div().text_xs().child(format!(
                    "Quenchlight {} · Phase 0 UI prototype",
                    self.info.version
                )),
            ))
    }
}

/// The layout a new user sees: project on the left, editors in the centre,
/// terminal/build/problems at the bottom and a closed assistant on the right.
fn default_layout(area: &mut DockArea, window: &mut Window, cx: &mut Context<DockArea>) {
    let tabs = |kinds: &[ToolKind], cx: &mut App| {
        kinds.iter().fold(DockLayout::tabs(), |layout, &kind| {
            let panel = panel_handle(ToolPanel::new(kind, cx));
            layout.panel_view(panel, cx)
        })
    };

    let main = panel_handle(EditorPanel::new("main.rs", window, cx));
    let player = panel_handle(EditorPanel::new("Player.cpp", window, cx));
    let editors = DockLayout::tabs()
        .panel_view(main, cx)
        .panel_view(player, cx);
    area.set_center(editors, window, cx);

    let left = tabs(&[ToolKind::Project], cx);
    area.set_dock(DockPlacement::Left, left, window, cx);
    area.set_dock_size(DockPlacement::Left, px(260.), window, cx);

    let bottom = tabs(
        &[ToolKind::Terminal, ToolKind::Build, ToolKind::Problems],
        cx,
    );
    area.set_dock(DockPlacement::Bottom, bottom, window, cx);
    area.set_dock_size(DockPlacement::Bottom, px(220.), window, cx);

    let right = tabs(&[ToolKind::Assistant], cx);
    area.set_dock(DockPlacement::Right, right, window, cx);
    area.set_dock_size(DockPlacement::Right, px(320.), window, cx);
    area.toggle_dock(DockPlacement::Right, window, cx);
}

fn save_layout(dock: &Entity<DockArea>, store: &LayoutStore, cx: &App) {
    let state = dock.read(cx).dump(cx);
    match store.save(&state) {
        Ok(()) => tracing::debug!(path = ?store.path(), "layout saved"),
        Err(err) => tracing::warn!(%err, "failed to save layout"),
    }
}
