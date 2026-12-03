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
    App, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task,
    Window, div, px,
};

use crate::LaunchInfo;
use crate::layout_store::{LAYOUT_VERSION, LayoutStore};
use crate::panels::{EditorPanel, ToolKind, ToolPanel};

/// How long the layout must be unchanged before it is written to disk.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

pub struct Workbench {
    info: LaunchInfo,
    dock: Entity<DockArea>,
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

        // Write any pending change before the window goes away.
        window.on_window_should_close(cx, {
            let dock = dock.clone();
            let store = store.clone();
            move |_, cx| {
                save_layout(&dock, &store, cx);
                true
            }
        });

        Self {
            info,
            dock,
            store,
            pending_save: None,
            _subscriptions: vec![subscription],
        }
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
        // Build, Run and Debug are visual placeholders until Phase 3.
        let action = |id: &'static str, label: &'static str| {
            Button::new(id).ghost().xsmall().label(label).disabled(true)
        };
        h_flex()
            .gap_1()
            .child(action("build", "Build"))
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
            .child(
                StatusBar::new()
                    .left(div().text_xs().child("No project open"))
                    .right(div().text_xs().child(format!(
                        "Quenchlight {} · Phase 0 UI prototype",
                        self.info.version
                    ))),
            )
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
