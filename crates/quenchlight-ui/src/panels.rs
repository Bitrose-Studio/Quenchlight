//! The panels docked in the workbench.
//!
//! These are placeholders for POC 1. They prove that tool windows dock, tab,
//! resize and persist, and the editor panel provides real text input for
//! keyboard and IME testing. Real content arrives in later POCs.

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::dock::{
    BasePanel, BasePanelView, Panel, PanelEvent, PanelInfo, PanelState, panel_handle,
    register_panel,
};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::v_flex;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div,
};

/// A tool window around the editor area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Project,
    Terminal,
    Build,
    Problems,
    Assistant,
}

impl ToolKind {
    pub const ALL: [ToolKind; 5] = [
        ToolKind::Project,
        ToolKind::Terminal,
        ToolKind::Build,
        ToolKind::Problems,
        ToolKind::Assistant,
    ];

    /// The persisted name. Never change it once released.
    fn panel_name(self) -> &'static str {
        match self {
            ToolKind::Project => "tool.project",
            ToolKind::Terminal => "tool.terminal",
            ToolKind::Build => "tool.build",
            ToolKind::Problems => "tool.problems",
            ToolKind::Assistant => "tool.assistant",
        }
    }

    fn title(self) -> &'static str {
        match self {
            ToolKind::Project => "Project",
            ToolKind::Terminal => "Terminal",
            ToolKind::Build => "Build",
            ToolKind::Problems => "Problems",
            ToolKind::Assistant => "Assistant",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            ToolKind::Project => "Project explorer: files, targets and modules (POC 4).",
            ToolKind::Terminal => "Integrated terminal (Phase 3).",
            ToolKind::Build => "Build output (Phase 3).",
            ToolKind::Problems => "Diagnostics from language servers and builds (Phase 2).",
            ToolKind::Assistant => "Optional AI assistant (Phase 5).",
        }
    }
}

/// A placeholder tool window.
pub struct ToolPanel {
    kind: ToolKind,
    focus: FocusHandle,
}

impl ToolPanel {
    pub fn new(kind: ToolKind, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            kind,
            focus: cx.focus_handle(),
        })
    }
}

impl BasePanel for ToolPanel {
    fn panel_name(&self) -> &'static str {
        self.kind.panel_name()
    }
}

impl Panel for ToolPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.kind.title()
    }
}

impl EventEmitter<PanelEvent> for ToolPanel {}

impl Focusable for ToolPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ToolPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .p_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(self.kind.placeholder())
    }
}

const EDITOR_PANEL: &str = "editor";

/// An editor tab. Uses the GPUI Kit code editor so that typing, selection and
/// IME can be tested; the real editor engine is POC 2.
pub struct EditorPanel {
    file: SharedString,
    state: Entity<EditorState>,
}

impl EditorPanel {
    pub fn new(file: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let file = file.into();
        let text = sample_text(&file);
        cx.new(|cx| Self {
            state: cx.new(|cx| EditorState::new(window, cx).default_value(text)),
            file,
        })
    }
}

impl BasePanel for EditorPanel {
    fn panel_name(&self) -> &'static str {
        EDITOR_PANEL
    }

    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(EDITOR_PANEL);
        state.info = PanelInfo::panel(serde_json::json!({ "file": self.file }));
        state
    }
}

impl Panel for EditorPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.file.clone()
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for EditorPanel {}

impl Focusable for EditorPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl Render for EditorPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(Editor::new(&self.state).bordered(false).h_full())
    }
}

fn sample_text(file: &str) -> String {
    format!(
        "// {file}\n// Placeholder buffer for POC 1: type here to test keyboard input,\n\
         // IME composition (e.g. Japanese or Chinese), selection and scrolling.\n\n\
         fn main() {{\n    println!(\"Hello from Quenchlight\");\n}}\n"
    )
}

/// Register every panel with the dock so saved layouts can rebuild them.
pub fn register(cx: &mut App) {
    for kind in ToolKind::ALL {
        register_panel(cx, kind.panel_name(), move |_, _, cx| {
            panel_handle(ToolPanel::new(kind, cx))
        });
    }
    register_panel(cx, EDITOR_PANEL, |context, window, cx| {
        let file = match &context.state().info {
            PanelInfo::Panel(info) => info.get("file").and_then(|f| f.as_str()).map(str::to_owned),
            _ => None,
        }
        .unwrap_or_else(|| "untitled".to_owned());
        panel_handle(EditorPanel::new(file, window, cx)) as Arc<dyn BasePanelView>
    });
}
