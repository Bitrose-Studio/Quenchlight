//! What the Project and Build tool windows show. Both only render the
//! [`ProjectHub`]; clicking a task asks the hub to run it.

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, div,
};
use quenchlight_build::ProblemSeverity;
use quenchlight_project_model::{Project, TaskKind};

use crate::project_hub::{LoadState, ProjectHub};

/// Tasks worth a button in the Project panel, in this order.
const PANEL_TASKS: [TaskKind; 5] = [
    TaskKind::Build,
    TaskKind::GenerateCompileCommands,
    TaskKind::Run,
    TaskKind::Test,
    TaskKind::Clean,
];

pub fn project_view(hub: &Entity<ProjectHub>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let warning = theme.warning;
    let danger = theme.danger;
    let state = hub.read(cx);
    let body = match state.state() {
        LoadState::NoFolder => v_flex()
            .gap_1()
            .text_color(muted)
            .child("No project folder.")
            .child("Start Quenchlight with a folder: quenchlight <folder>")
            .into_any_element(),
        LoadState::Loading => div()
            .text_color(muted)
            .child(format!(
                "Loading {}…",
                state
                    .folder()
                    .map(|f| f.display().to_string())
                    .unwrap_or_default()
            ))
            .into_any_element(),
        LoadState::Loaded { projects, errors } => {
            let mut list = v_flex().gap_3();
            for error in errors {
                list = list.child(div().text_color(danger).child(error.clone()));
            }
            for (index, project) in projects.iter().enumerate() {
                list = list.child(project_card(
                    hub,
                    project,
                    index,
                    state.is_running(),
                    muted,
                    warning,
                ));
            }
            list.into_any_element()
        }
    };
    div()
        .id("project-panel")
        .size_full()
        .overflow_y_scroll()
        .p_2()
        .text_sm()
        .child(body)
        .into_any_element()
}

fn project_card(
    hub: &Entity<ProjectHub>,
    project: &Project,
    index: usize,
    busy: bool,
    muted: gpui_kit::Hsla,
    warning: gpui_kit::Hsla,
) -> impl IntoElement {
    let toolchain = project
        .toolchain
        .as_ref()
        .map(|t| format!("{} {}", t.name, t.version.as_deref().unwrap_or("")))
        .unwrap_or_else(|| "toolchain not found".to_owned());
    let mut card = v_flex()
        .gap_1()
        .child(
            div()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(format!("{} · {}", project.name, project.kind)),
        )
        .child(div().text_xs().text_color(muted).child(toolchain));
    for warning_text in &project.warnings {
        card = card.child(
            div()
                .text_xs()
                .text_color(warning)
                .child(format!("⚠ {warning_text}")),
        );
    }

    let mut buttons = h_flex().flex_wrap().gap_1();
    let mut shown = 0;
    for kind in PANEL_TASKS {
        for (task_index, task) in project
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.kind == kind)
        {
            // Keep the panel short: per-target tasks are many in big projects.
            if shown >= 8 {
                break;
            }
            shown += 1;
            let task = task.clone();
            let hub = hub.clone();
            let id = SharedString::from(format!("task-{index}-{task_index}"));
            buttons = buttons.child(
                Button::new(id)
                    .xsmall()
                    .outline()
                    .label(task.label.clone())
                    .disabled(busy)
                    .on_click(move |_, _, cx| {
                        hub.update(cx, |hub, cx| hub.run(&task, cx));
                    }),
            );
        }
    }
    card = card.child(buttons);

    card = card.child(section_title(
        format!("Modules ({})", project.modules.len()),
        muted,
    ));
    for module in &project.modules {
        let plugin = module
            .plugin
            .as_ref()
            .map(|p| format!(" · plugin {p}"))
            .unwrap_or_default();
        let mut row = v_flex()
            .pl_2()
            .child(format!("{} ({}){plugin}", module.name, module.kind));
        if !module.dependencies.is_empty() {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("→ {}", module.dependencies.join(", "))),
            );
        }
        card = card.child(row);
    }
    card = card.child(section_title(
        format!("Targets ({})", project.targets.len()),
        muted,
    ));
    for target in &project.targets {
        card = card.child(
            div()
                .pl_2()
                .child(format!("{} ({})", target.name, target.kind)),
        );
    }
    card
}

fn section_title(text: String, muted: gpui_kit::Hsla) -> impl IntoElement {
    div().pt_1().text_xs().text_color(muted).child(text)
}

/// The Build panel. `scroll` keeps the output at its newest line while a
/// task runs.
pub fn build_view(hub: &Entity<ProjectHub>, scroll: &ScrollHandle, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, danger, warning, success) = (
        theme.muted_foreground,
        theme.danger,
        theme.warning,
        theme.success,
    );
    let state = hub.read(cx);

    let status = match (state.running_label(), state.last()) {
        (Some(label), _) => div().child(format!("Running: {label}")),
        (None, Some(last)) => div()
            .text_color(if last.success { success } else { danger })
            .child(format!("{}: {}", last.label, last.text)),
        (None, None) => div()
            .text_color(muted)
            .child("No task has run yet. Use Build in the toolbar or a task in the Project panel."),
    };
    let errors = state
        .problems()
        .iter()
        .filter(|p| p.severity == ProblemSeverity::Error)
        .count();
    let warnings = state.problems().len() - errors;
    let mut header = h_flex().gap_2().items_center().child(status);
    if !state.problems().is_empty() {
        header = header.child(
            div()
                .text_color(if errors > 0 { danger } else { warning })
                .child(format!("{errors} errors, {warnings} warnings")),
        );
    }
    if state.is_running() {
        let hub = hub.clone();
        header = header.child(
            Button::new("cancel-task")
                .xsmall()
                .outline()
                .label("Cancel")
                .on_click(move |_, _, cx| hub.update(cx, |hub, _| hub.cancel())),
        );
    }

    // The newest lines, so a long build stays readable without a list view.
    let output = state.output();
    let skip = output.len().saturating_sub(400);
    let mut lines = v_flex().font_family("monospace").text_xs();
    for line in output.iter().skip(skip) {
        lines = lines.child(div().whitespace_nowrap().child(line.clone()));
    }

    v_flex()
        .size_full()
        .p_2()
        .gap_1()
        .text_sm()
        .child(header)
        .child(
            div()
                .id("build-output")
                .track_scroll(scroll)
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .child(lines),
        )
        .into_any_element()
}
