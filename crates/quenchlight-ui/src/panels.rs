//! The panels docked in the workbench.
//!
//! The Project and Build tool windows show the open project (POC 4); the
//! others are placeholders until later phases. Editor tabs host the code
//! editor view.

use std::path::Path;
use std::sync::Arc;

use crate::code_editor::CodeEditor;
use crate::language_hub::LanguageHub;
use crate::project_hub::ProjectHub;
use crate::project_panels;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::dock::{
    BasePanel, BasePanelView, Panel, PanelEvent, PanelInfo, PanelState, panel_handle,
    register_panel,
};
use gpui_kit::component::v_flex;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, Styled as _, Subscription, Window, div,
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
            ToolKind::Project => "Project explorer: files, targets and modules.",
            ToolKind::Terminal => "Integrated terminal (Phase 3).",
            ToolKind::Build => "Build output.",
            ToolKind::Problems => "Diagnostics from language servers and builds (Phase 2).",
            ToolKind::Assistant => "Optional AI assistant (Phase 5).",
        }
    }
}

/// A tool window. Project and Build show the [`ProjectHub`]; the others are
/// placeholders until their phase.
pub struct ToolPanel {
    kind: ToolKind,
    focus: FocusHandle,
    hub: Option<Entity<ProjectHub>>,
    scroll: ScrollHandle,
    /// Output lines seen at the last render, to follow new output.
    seen_lines: usize,
    _observe: Option<Subscription>,
}

impl ToolPanel {
    pub fn new(kind: ToolKind, cx: &mut App) -> Entity<Self> {
        let hub = matches!(kind, ToolKind::Project | ToolKind::Build)
            .then(|| ProjectHub::global(cx))
            .flatten();
        cx.new(|cx| Self {
            kind,
            focus: cx.focus_handle(),
            _observe: hub
                .as_ref()
                .map(|hub| cx.observe(hub, |_, _, cx| cx.notify())),
            hub,
            scroll: ScrollHandle::new(),
            seen_lines: 0,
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
        match (&self.hub, self.kind) {
            (Some(hub), ToolKind::Project) => project_panels::project_view(hub, cx),
            (Some(hub), ToolKind::Build) => {
                let lines = hub.read(cx).output().len();
                if lines != self.seen_lines {
                    self.seen_lines = lines;
                    self.scroll.scroll_to_bottom();
                }
                project_panels::build_view(hub, &self.scroll, cx)
            }
            _ => v_flex()
                .size_full()
                .p_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(self.kind.placeholder())
                .into_any_element(),
        }
    }
}

const EDITOR_PANEL: &str = "editor";

/// An editor tab. `file` is a path: an existing file is opened, any other
/// name shows a sample for its language.
pub struct EditorPanel {
    file: SharedString,
    title: SharedString,
    view: Entity<CodeEditor>,
}

impl EditorPanel {
    pub fn new(file: impl Into<SharedString>, _window: &mut Window, cx: &mut App) -> Entity<Self> {
        let file = file.into();
        let path = Path::new(file.as_ref()).to_path_buf();
        let text = if path.is_file() {
            match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => {
                    tracing::warn!(%err, file = %path.display(), "cannot open file");
                    format!(
                        "// Cannot open {}: {err}
",
                        path.display()
                    )
                }
            }
        } else {
            sample_text(&path)
        };
        let title = path
            .file_name()
            .map_or_else(|| file.to_string(), |n| n.to_string_lossy().into_owned())
            .into();
        let hub = LanguageHub::global(cx);
        let panel = cx.new(|cx| Self {
            view: cx.new(|cx| CodeEditor::new(&text, &path, hub.clone(), cx)),
            file,
            title,
        });
        if let Some(hub) = hub
            && path.is_file()
        {
            let weak = panel.downgrade();
            hub.update(cx, |hub, _| hub.register_editor(&path, weak));
        }
        panel
    }

    pub fn view(&self) -> &Entity<CodeEditor> {
        &self.view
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
        self.title.clone()
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for EditorPanel {}

impl Focusable for EditorPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }
}

impl Render for EditorPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

/// Sample text for a tab that is not backed by a file.
fn sample_text(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    match ext {
        "cpp" | "h" => include_str!("samples/Player.cpp").to_owned(),
        _ => include_str!("samples/main.rs").to_owned(),
    }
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
