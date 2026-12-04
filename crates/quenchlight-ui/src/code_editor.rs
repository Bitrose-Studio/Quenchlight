//! The code editor view: draws a `quenchlight-editor` model with syntax
//! highlighting from `quenchlight-syntax`, and feeds it keyboard, mouse and
//! IME input.
//!
//! Only visible lines are shaped and highlighted each frame, so cost depends
//! on the window size, not the file size. The view also measures itself: the
//! time from an input event to the end of the next paint, and the time spent
//! preparing and painting each frame, shown in the corner and logged under
//! the `quenchlight::perf` target.

mod lsp;

use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, Hsla, InspectorElementId,
    InteractiveElement as _, IntoElement, KeyBinding, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, ParentElement as _, Pixels, Point, Render,
    ScrollEvent, ShapedLine, SharedString, Style, Styled as _, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, actions, div, fill, font, point, px, relative, rgb, rgba, size,
};
use quenchlight_editor::{Editor, Selection};
use quenchlight_language::Severity;
use quenchlight_syntax::{HighlightKind, Language, SyntaxTree};

use crate::language_hub::LanguageHub;

const CONTEXT: &str = "CodeEditor";
const FONT_SIZE: f32 = 14.;
const LINE_HEIGHT: f32 = 20.;
const TAB_WIDTH: usize = 4;
const GUTTER_PADDING: f32 = 16.;
const TEXT_PADDING: f32 = 8.;
/// Larger files open without syntax highlighting: parsing runs on the UI
/// thread, and above this size a re-parse no longer fits in a frame.
const MAX_SYNTAX_BYTES: usize = 4 * 1024 * 1024;
/// Samples kept for the on-screen figures.
const PERF_WINDOW: usize = 100;
/// Keystrokes between `quenchlight::perf` log lines.
const PERF_LOG_EVERY: usize = 200;

actions!(
    code_editor,
    [
        Backspace,
        Delete,
        Newline,
        Tab,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        MoveHome,
        MoveEnd,
        SelectHome,
        SelectEnd,
        PageUp,
        PageDown,
        SelectAll,
        AddCursorAbove,
        AddCursorBelow,
        Escape,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        Complete,
        GoToDefinition,
    ]
);

/// Bind the editor's keys. Call once at startup.
pub fn init(cx: &mut App) {
    let ctx = Some(CONTEXT);
    // Cmd on macOS, Ctrl elsewhere.
    macro_rules! primary {
        ($key:literal) => {
            if cfg!(target_os = "macos") {
                concat!("cmd-", $key)
            } else {
                concat!("ctrl-", $key)
            }
        };
    }
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("shift-backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("enter", Newline, ctx),
        KeyBinding::new("shift-enter", Newline, ctx),
        KeyBinding::new("tab", Tab, ctx),
        KeyBinding::new("left", MoveLeft, ctx),
        KeyBinding::new("right", MoveRight, ctx),
        KeyBinding::new("up", MoveUp, ctx),
        KeyBinding::new("down", MoveDown, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("shift-up", SelectUp, ctx),
        KeyBinding::new("shift-down", SelectDown, ctx),
        KeyBinding::new("home", MoveHome, ctx),
        KeyBinding::new("end", MoveEnd, ctx),
        KeyBinding::new("shift-home", SelectHome, ctx),
        KeyBinding::new("shift-end", SelectEnd, ctx),
        KeyBinding::new("pageup", PageUp, ctx),
        KeyBinding::new("pagedown", PageDown, ctx),
        KeyBinding::new(primary!("a"), SelectAll, ctx),
        KeyBinding::new("alt-shift-up", AddCursorAbove, ctx),
        KeyBinding::new("alt-shift-down", AddCursorBelow, ctx),
        KeyBinding::new("escape", Escape, ctx),
        KeyBinding::new(primary!("z"), Undo, ctx),
        KeyBinding::new(primary!("shift-z"), Redo, ctx),
        KeyBinding::new(primary!("c"), Copy, ctx),
        KeyBinding::new(primary!("x"), Cut, ctx),
        KeyBinding::new(primary!("v"), Paste, ctx),
        KeyBinding::new("ctrl-space", Complete, ctx),
        KeyBinding::new("f12", GoToDefinition, ctx),
    ];
    if !cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("ctrl-y", Redo, ctx),
            KeyBinding::new("ctrl-alt-up", AddCursorAbove, ctx),
            KeyBinding::new("ctrl-alt-down", AddCursorBelow, ctx),
        ]);
    }
    cx.bind_keys(bindings);
}

fn mono_font() -> gpui_kit::Font {
    if cfg!(target_os = "macos") {
        font("Menlo")
    } else if cfg!(target_os = "windows") {
        font("Consolas")
    } else {
        font("DejaVu Sans Mono")
    }
}

fn highlight_color(kind: HighlightKind) -> Option<Hsla> {
    let color = match kind {
        HighlightKind::Keyword => 0xC594E0,
        HighlightKind::Function => 0xE6D49A,
        HighlightKind::Type => 0x5CCFB4,
        HighlightKind::String => 0xD99A7A,
        HighlightKind::Number => 0xB8D4A8,
        HighlightKind::Comment => 0x6E9E62,
        HighlightKind::Constant => 0x62C4F2,
        HighlightKind::Variable | HighlightKind::Property => 0xA6D4F2,
        HighlightKind::Attribute => 0xD9BE82,
        HighlightKind::Label => 0xCFCFCF,
        HighlightKind::Operator | HighlightKind::Punctuation | HighlightKind::Other => {
            return None;
        }
    };
    Some(rgb(color).into())
}

/// Rolling timing figures.
#[derive(Default)]
struct Perf {
    /// When the oldest input not yet painted arrived.
    pending_input: Option<Instant>,
    input_to_paint: VecDeque<Duration>,
    frame: VecDeque<Duration>,
    inputs_since_log: usize,
    log_max: Duration,
    log_total: Duration,
}

impl Perf {
    fn push(samples: &mut VecDeque<Duration>, sample: Duration) {
        if samples.len() == PERF_WINDOW {
            samples.pop_front();
        }
        samples.push_back(sample);
    }

    fn summary(samples: &VecDeque<Duration>) -> (f64, f64) {
        let max = samples.iter().max().copied().unwrap_or_default();
        let avg = if samples.is_empty() {
            Duration::ZERO
        } else {
            samples.iter().sum::<Duration>() / samples.len() as u32
        };
        (avg.as_secs_f64() * 1e3, max.as_secs_f64() * 1e3)
    }

    fn record_frame(&mut self, frame: Duration) {
        Self::push(&mut self.frame, frame);
        let Some(input) = self.pending_input.take() else {
            return;
        };
        let latency = input.elapsed();
        Self::push(&mut self.input_to_paint, latency);
        self.inputs_since_log += 1;
        self.log_total += latency;
        self.log_max = self.log_max.max(latency);
        if self.inputs_since_log == PERF_LOG_EVERY {
            let (frame_avg, frame_max) = Self::summary(&self.frame);
            tracing::info!(
                target: "quenchlight::perf",
                inputs = PERF_LOG_EVERY,
                input_to_paint_avg_ms = self.log_total.as_secs_f64() * 1e3 / PERF_LOG_EVERY as f64,
                input_to_paint_max_ms = self.log_max.as_secs_f64() * 1e3,
                frame_avg_ms = frame_avg,
                frame_max_ms = frame_max,
                "editor latency"
            );
            self.inputs_since_log = 0;
            self.log_total = Duration::ZERO;
            self.log_max = Duration::ZERO;
        }
    }

    fn overlay(&self) -> String {
        let (key_avg, key_max) = Self::summary(&self.input_to_paint);
        let (frame_avg, frame_max) = Self::summary(&self.frame);
        format!("input→paint {key_avg:.1}/{key_max:.1} ms · frame {frame_avg:.1}/{frame_max:.1} ms")
    }
}

/// A buffer line as drawn: tabs expanded to spaces and control characters
/// replaced, with a map from buffer bytes to display bytes.
struct DisplayLine {
    text: String,
    /// `to_display[i]` is the display offset of buffer byte `i` of the line;
    /// one extra entry for the line end.
    to_display: Vec<usize>,
}

impl DisplayLine {
    fn new(line: &str) -> Self {
        let mut text = String::with_capacity(line.len());
        let mut to_display = Vec::with_capacity(line.len() + 1);
        let mut column = 0;
        for ch in line.chars() {
            let start = text.len();
            to_display.extend(std::iter::repeat_n(start, ch.len_utf8()));
            if ch == '\t' {
                let width = TAB_WIDTH - column % TAB_WIDTH;
                text.extend(std::iter::repeat_n(' ', width));
                column += width;
            } else if ch.is_control() {
                text.push(' ');
                column += 1;
            } else {
                text.push(ch);
                column += 1;
            }
        }
        to_display.push(text.len());
        Self { text, to_display }
    }

    fn display_offset(&self, column: usize) -> usize {
        self.to_display[column.min(self.to_display.len() - 1)]
    }

    /// The buffer column of a display offset. Inside an expanded tab this is
    /// the position after the tab.
    fn buffer_column(&self, display: usize) -> usize {
        self.to_display.partition_point(|&d| d < display)
    }
}

/// What the last frame drew, for mouse hit-testing and IME positioning.
struct VisibleLine {
    row: usize,
    start: usize,
    display: DisplayLine,
    shaped: ShapedLine,
}

#[derive(Default)]
struct LastLayout {
    /// Top-left of the text area, in window coordinates, at scroll offset 0.
    text_origin: Point<Pixels>,
    lines: Vec<VisibleLine>,
    /// Below the primary cursor, relative to the view: where the completion
    /// menu opens.
    cursor_anchor: Option<Point<Pixels>>,
}

impl LastLayout {
    fn line_for_row(&self, row: usize) -> Option<&VisibleLine> {
        self.lines.iter().find(|l| l.row == row)
    }

    fn x_for(&self, line: &VisibleLine, column: usize) -> Pixels {
        line.shaped.x_for_index(line.display.display_offset(column))
    }
}

pub struct CodeEditor {
    focus: FocusHandle,
    editor: Editor,
    syntax: Option<SyntaxTree>,
    indent_unit: &'static str,
    scroll_y: Pixels,
    scroll_x: Pixels,
    /// Scroll horizontally to the primary cursor at the next frame.
    reveal_x: bool,
    viewport_height: Pixels,
    autoscroll: bool,
    marked: Option<Range<usize>>,
    selecting: bool,
    layout: LastLayout,
    perf: Perf,
    /// Language services, when a server handles this file.
    lsp: Option<lsp::LspLink>,
    /// Scroll this row to the middle at the next layout.
    center_row: Option<usize>,
}

impl CodeEditor {
    /// An editor for `text`. `path` picks the language. With a hub, and when
    /// `path` is a file on disk, language services are started for it.
    pub fn new(
        text: &str,
        path: &Path,
        hub: Option<Entity<LanguageHub>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = Editor::new(text);
        let language = Language::from_path(path);
        if language.is_some() && text.len() > MAX_SYNTAX_BYTES {
            tracing::warn!(
                file = %path.display(),
                bytes = text.len(),
                "file too large for syntax highlighting on the UI thread"
            );
        }
        let language = language.filter(|_| text.len() <= MAX_SYNTAX_BYTES);
        let syntax = language.and_then(|language| {
            let started = Instant::now();
            match SyntaxTree::parse(language, editor.buffer()) {
                Ok(tree) => {
                    tracing::info!(
                        target: "quenchlight::perf",
                        file = %path.display(),
                        language = language.name(),
                        bytes = text.len(),
                        parse_ms = started.elapsed().as_secs_f64() * 1e3,
                        "parsed"
                    );
                    Some(tree)
                }
                Err(err) => {
                    tracing::warn!(%err, file = %path.display(), "no syntax highlighting");
                    None
                }
            }
        });
        let uses_tabs = text.lines().take(500).any(|l| l.starts_with('\t'));
        let mut this = Self {
            focus: cx.focus_handle(),
            editor,
            syntax,
            indent_unit: if uses_tabs { "\t" } else { "    " },
            scroll_y: px(0.),
            scroll_x: px(0.),
            reveal_x: false,
            viewport_height: px(0.),
            autoscroll: false,
            marked: None,
            selecting: false,
            layout: LastLayout::default(),
            perf: Perf::default(),
            lsp: None,
            center_row: None,
        };
        if let Some(hub) = hub {
            this.attach_language(hub, path, cx);
        }
        this
    }

    fn line_height() -> Pixels {
        px(LINE_HEIGHT)
    }

    fn mark_input(&mut self) {
        self.perf.pending_input.get_or_insert_with(Instant::now);
    }

    /// Run an editing or movement command and bring everything up to date.
    fn command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Editor),
    ) {
        self.mark_input();
        f(&mut self.editor);
        self.marked = None;
        self.after_change(window, cx);
    }

    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.editor.take_changes();
        if !changes.is_empty() {
            if let Some(syntax) = &mut self.syntax
                && let Err(err) = syntax.update(self.editor.buffer(), &changes)
            {
                tracing::warn!(%err, "syntax update failed; highlighting off");
                self.syntax = None;
            }
            self.sync_language(&changes, cx);
            window.notify_text_input_changed(&self.focus);
        }
        window.notify_text_selection_changed(&self.focus);
        self.update_menu();
        self.autoscroll = true;
        self.reveal_x = true;
        cx.notify();
    }

    fn primary(&self) -> Selection {
        self.editor
            .selections()
            .last()
            .copied()
            .unwrap_or(Selection::cursor(0))
    }

    fn page_rows(&self) -> usize {
        ((self.viewport_height / Self::line_height()) as usize)
            .saturating_sub(1)
            .max(1)
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.selected_text();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.selected_text();
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let selected: Vec<Selection> = self
            .editor
            .selections()
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect();
        self.command(window, cx, |e| {
            e.set_selections(selected);
            e.backspace();
        });
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.command(window, cx, |e| e.paste(&text));
        }
    }

    fn page(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.page_rows();
        let delta = Self::line_height() * rows as f32;
        self.scroll_y = if down {
            self.scroll_y + delta
        } else {
            self.scroll_y - delta
        };
        self.command(window, cx, |e| {
            for _ in 0..rows {
                if down {
                    e.move_down(false);
                } else {
                    e.move_up(false);
                }
            }
        });
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(Self::line_height());
        if event.modifiers.shift && delta.x == px(0.) {
            self.scroll_x -= delta.y;
        } else {
            self.scroll_y -= delta.y;
            self.scroll_x -= delta.x;
        }
        self.scroll_x = self.scroll_x.max(px(0.));
        self.autoscroll = false;
        self.reveal_x = false;
        self.mark_input();
        cx.notify();
    }

    /// The buffer offset under a window position, from the last frame.
    fn offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        let first = self.layout.lines.first()?;
        let last = self.layout.lines.last()?;
        let y = position.y - self.layout.text_origin.y + self.scroll_y;
        let row = if y < px(0.) {
            0
        } else {
            (y / Self::line_height()) as usize
        };
        let line = if row < first.row {
            first
        } else if row > last.row {
            last
        } else {
            self.layout.line_for_row(row)?
        };
        if row >= self.editor.buffer().line_count() {
            return Some(self.editor.buffer().len());
        }
        let x = position.x - self.layout.text_origin.x;
        let display = line.shaped.closest_index_for_x(x);
        Some(line.start + line.display.buffer_column(display))
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Some(offset) = self.offset_at(event.position) else {
            return;
        };
        let go_to_definition = if cfg!(target_os = "macos") {
            event.modifiers.platform
        } else {
            event.modifiers.control
        };
        if go_to_definition && self.lsp.is_some() {
            self.command(window, cx, |e| {
                e.set_selections([Selection::cursor(offset)])
            });
            self.go_to_definition(cx);
            return;
        }
        let primary = self.primary();
        let mut selections = self.editor.selections().to_vec();
        self.command(window, cx, |e| {
            if event.modifiers.alt {
                selections.push(Selection::cursor(offset));
                e.set_selections(selections);
            } else if event.modifiers.shift {
                e.set_selections([Selection::new(primary.anchor, offset)]);
            } else {
                e.set_selections([Selection::cursor(offset)]);
            }
        });
        self.selecting = true;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(offset) = self.offset_at(event.position) else {
            return;
        };
        let primary = self.primary();
        if primary.head == offset {
            return;
        }
        let mut selections = self.editor.selections().to_vec();
        selections.pop();
        selections.push(Selection::new(primary.anchor, offset));
        self.command(window, cx, |e| e.set_selections(selections));
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    /// Clamp the scroll position, and scroll to the primary cursor after a
    /// command.
    fn prepare_scroll(&mut self, height: Pixels) {
        let lh = Self::line_height();
        self.viewport_height = height;
        if let Some(row) = self.center_row.take() {
            self.autoscroll = false;
            self.scroll_y = lh * row as f32 - height / 2.;
        }
        if self.autoscroll {
            self.autoscroll = false;
            let row = self
                .editor
                .buffer()
                .offset_to_point(self.primary().head)
                .row;
            let top = lh * row as f32;
            if top < self.scroll_y {
                self.scroll_y = top;
            } else if top + lh > self.scroll_y + height {
                self.scroll_y = top + lh - height;
            }
        }
        let lines = self.editor.buffer().line_count();
        let max = lh * lines.saturating_sub(1) as f32;
        self.scroll_y = self.scroll_y.max(px(0.)).min(max);
    }

    fn offset_utf16(&self, offset: usize) -> usize {
        self.editor.buffer().offset_to_utf16_index(offset)
    }

    fn range_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_utf16(range.start)..self.offset_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let buffer = self.editor.buffer();
        buffer.utf16_index_to_offset(range.start)..buffer.utf16_index_to_offset(range.end)
    }

    /// The range an IME replacement applies to: the one given, else the text
    /// being composed, else `None` for "every selection".
    fn ime_target(&self, range_utf16: Option<Range<usize>>) -> Option<Range<usize>> {
        let range = range_utf16
            .map(|r| self.range_from_utf16(&r))
            .or_else(|| self.marked.clone())?;
        // A replacement of exactly the primary selection is ordinary typing
        // and applies at every cursor.
        (range != self.primary().range() || self.marked.is_some()).then_some(range)
    }
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_utf16(&range));
        Some(self.editor.buffer().text_in(range))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let primary = self.primary();
        Some(UTF16Selection {
            range: self.range_utf16(&primary.range()),
            reversed: primary.is_reversed(),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.range_from_utf16(&range_utf16);
        self.editor
            .set_selections([Selection::new(range.start, range.end)]);
        self.after_change(window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.editor.buffer().len_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Keys such as Enter and Backspace arrive as actions; ignore their
        // control characters if a platform also sends them as text.
        if !text.is_empty() && text.chars().all(char::is_control) {
            return;
        }
        let target = self.ime_target(range_utf16);
        self.mark_input();
        if let Some(range) = target {
            self.editor
                .set_selections([Selection::new(range.start, range.end)]);
        }
        self.editor.insert(text);
        self.marked = None;
        self.after_change(window, cx);
        self.after_typing(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self
            .ime_target(range_utf16)
            .unwrap_or_else(|| self.primary().range());
        self.mark_input();
        self.editor
            .set_selections([Selection::new(range.start, range.end)]);
        self.editor.insert(text);
        self.marked = (!text.is_empty()).then(|| range.start..range.start + text.len());
        if let Some(selected) = selected_utf16 {
            let base = self.offset_utf16(range.start);
            let len = text.encode_utf16().count();
            let local = base + selected.start.min(len)..base + selected.end.min(len);
            let range = self.range_from_utf16(&local);
            self.editor
                .set_selections([Selection::new(range.start, range.end)]);
        }
        self.after_change(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let buffer = self.editor.buffer();
        let start = buffer.offset_to_point(range.start);
        let end = buffer.offset_to_point(range.end);
        let line = self.layout.line_for_row(start.row)?;
        let lh = Self::line_height();
        let top = self.layout.text_origin.y + lh * start.row as f32 - self.scroll_y;
        let x0 = self.layout.text_origin.x + self.layout.x_for(line, start.column);
        let x1 = if end.row == start.row {
            self.layout.text_origin.x + self.layout.x_for(line, end.column)
        } else {
            x0
        };
        Some(Bounds::from_corners(point(x0, top), point(x1, top + lh)))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_at(point)?;
        Some(self.offset_utf16(offset))
    }
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        macro_rules! on {
            ($action:ty, |$e:ident| $body:expr) => {
                cx.listener(|this, _: &$action, window, cx| {
                    this.command(window, cx, |$e: &mut Editor| $body)
                })
            };
        }
        let indent = self.indent_unit;
        let menu = self.render_menu(cx);
        div()
            .id("code-editor")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .cursor(CursorStyle::IBeam)
            .bg(rgb(0x1E1F22))
            .on_action(on!(Backspace, |e| e.backspace()))
            .on_action(on!(Delete, |e| e.delete()))
            .on_action(cx.listener(|this, _: &Newline, window, cx| {
                if this.menu_open() {
                    this.menu_accept(window, cx);
                } else {
                    this.command(window, cx, |e| e.newline());
                }
            }))
            .on_action(cx.listener(move |this, _: &Tab, window, cx| {
                if this.menu_open() {
                    this.menu_accept(window, cx);
                } else {
                    this.command(window, cx, |e| e.insert(indent));
                }
            }))
            .on_action(on!(MoveLeft, |e| e.move_left(false)))
            .on_action(on!(MoveRight, |e| e.move_right(false)))
            .on_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.menu_open() {
                    this.menu_move(-1, cx);
                } else {
                    this.command(window, cx, |e| e.move_up(false));
                }
            }))
            .on_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.menu_open() {
                    this.menu_move(1, cx);
                } else {
                    this.command(window, cx, |e| e.move_down(false));
                }
            }))
            .on_action(on!(SelectLeft, |e| e.move_left(true)))
            .on_action(on!(SelectRight, |e| e.move_right(true)))
            .on_action(on!(SelectUp, |e| e.move_up(true)))
            .on_action(on!(SelectDown, |e| e.move_down(true)))
            .on_action(on!(MoveHome, |e| e.move_home(false)))
            .on_action(on!(MoveEnd, |e| e.move_end(false)))
            .on_action(on!(SelectHome, |e| e.move_home(true)))
            .on_action(on!(SelectEnd, |e| e.move_end(true)))
            .on_action(on!(SelectAll, |e| e.select_all()))
            .on_action(on!(AddCursorAbove, |e| e.add_cursor_above()))
            .on_action(on!(AddCursorBelow, |e| e.add_cursor_below()))
            .on_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.menu_open() {
                    this.close_menu();
                    cx.notify();
                } else {
                    this.command(window, cx, |e| e.collapse_selections());
                }
            }))
            .on_action(cx.listener(|this, _: &Complete, _, cx| this.request_completion(cx)))
            .on_action(cx.listener(|this, _: &GoToDefinition, _, cx| this.go_to_definition(cx)))
            .on_action(on!(Undo, |e| {
                e.undo();
            }))
            .on_action(on!(Redo, |e| {
                e.redo();
            }))
            .on_action(cx.listener(|this, _: &PageUp, window, cx| this.page(false, window, cx)))
            .on_action(cx.listener(|this, _: &PageDown, window, cx| this.page(true, window, cx)))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .relative()
            .child(CodeEditorElement { view: cx.entity() })
            .children(menu)
    }
}

struct CodeEditorElement {
    view: Entity<CodeEditor>,
}

struct PaintLine {
    origin: Point<Pixels>,
    shaped: ShapedLine,
}

struct Prepaint {
    started: Instant,
    /// Where text may be drawn: right of the gutter.
    text_area: Bounds<Pixels>,
    current_line: Option<PaintQuad>,
    gutter: Vec<PaintLine>,
    lines: Vec<PaintLine>,
    quads: Vec<PaintQuad>,
    cursors: Vec<PaintQuad>,
    overlay: Option<(PaintQuad, PaintLine)>,
    /// The diagnostic message for the cursor position.
    message: Option<(PaintQuad, PaintLine)>,
    layout: LastLayout,
}

impl Element for CodeEditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let started = Instant::now();
        self.view
            .update(cx, |view, _| view.prepare_scroll(bounds.size.height));
        let view = self.view.read(cx);
        let buffer = view.editor.buffer();
        let lh = CodeEditor::line_height();
        let font_size = px(FONT_SIZE);
        let base_font = mono_font();
        let foreground: Hsla = rgb(0xD4D4D4).into();
        let text_system = window.text_system().clone();
        let run = |len: usize, color: Hsla| TextRun {
            len,
            font: base_font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shape = |text: String, runs: &[TextRun]| {
            text_system.shape_line(SharedString::from(text), font_size, runs, None)
        };

        // Gutter wide enough for the largest line number.
        let line_count = buffer.line_count();
        let widest = line_count.to_string();
        let digits_width = shape(widest.clone(), &[run(widest.len(), foreground)]).width;
        let gutter_width = digits_width + px(GUTTER_PADDING * 2.);
        let text_origin = point(
            bounds.left() + gutter_width + px(TEXT_PADDING),
            bounds.top(),
        );

        let first_row = ((view.scroll_y / lh) as usize).min(line_count.saturating_sub(1));
        let visible = (bounds.size.height / lh) as usize + 2;
        let rows = first_row..(first_row + visible).min(line_count);
        let y_of = |row: usize| bounds.top() + lh * row as f32 - view.scroll_y;

        // Highlight kinds for every visible byte; inner spans overwrite outer.
        let visible_bytes = buffer.line_start(rows.start)
            ..buffer.line_end(rows.end.saturating_sub(1).max(rows.start));
        let mut kinds: Vec<Option<HighlightKind>> = vec![None; visible_bytes.len()];
        if let Some(syntax) = &view.syntax
            && let Ok(spans) = syntax.highlights(buffer, visible_bytes.clone())
        {
            for span in spans {
                let start = span.range.start.max(visible_bytes.start) - visible_bytes.start;
                let end = span
                    .range
                    .end
                    .min(visible_bytes.end)
                    .saturating_sub(visible_bytes.start);
                if start < end {
                    kinds[start..end].fill(Some(span.kind));
                }
            }
        }

        // The most severe diagnostic covering each visible byte. An empty
        // range (a point) underlines the character after it.
        let mut marks: Vec<Option<Severity>> = vec![None; visible_bytes.len() + 1];
        let mut error_rows = std::collections::HashSet::new();
        if let Some(link) = &view.lsp {
            for diagnostic in &link.diagnostics {
                let mut range = diagnostic.range.clone();
                if range.is_empty() {
                    range.end = buffer.ceil_char_boundary((range.end + 1).min(buffer.len()));
                }
                if diagnostic.severity == Severity::Error {
                    error_rows.insert(buffer.offset_to_point(range.start).row);
                }
                let start = range.start.max(visible_bytes.start);
                let end = range.end.min(visible_bytes.end);
                for slot in marks
                    .iter_mut()
                    .take(end.saturating_sub(visible_bytes.start))
                    .skip(start.saturating_sub(visible_bytes.start))
                {
                    if slot.is_none_or(|s| diagnostic.severity < s) {
                        *slot = Some(diagnostic.severity);
                    }
                }
            }
        }

        let mut gutter = Vec::new();
        let mut lines = Vec::new();
        let mut layout_lines = Vec::new();
        let primary_row = buffer.offset_to_point(view.primary().head).row;
        let gutter_color: Hsla = rgb(0x6F737A).into();
        let gutter_active: Hsla = rgb(0xCED0D6).into();
        for row in rows.clone() {
            let start = buffer.line_start(row);
            let text = buffer.line_text(row);
            let display = DisplayLine::new(&text);

            // Group bytes of equal kind into text runs.
            let mut runs = Vec::new();
            let mut run_start = 0;
            for column in 1..=text.len() {
                let kind_at = |c: usize| {
                    kinds
                        .get(start + c - visible_bytes.start)
                        .copied()
                        .flatten()
                };
                let mark_at = |c: usize| {
                    marks
                        .get(start + c - visible_bytes.start)
                        .copied()
                        .flatten()
                };
                if column == text.len()
                    || kind_at(column) != kind_at(run_start)
                    || mark_at(column) != mark_at(run_start)
                {
                    if !text.is_char_boundary(column) {
                        continue;
                    }
                    let len = display.display_offset(column) - display.display_offset(run_start);
                    let color = kind_at(run_start)
                        .and_then(highlight_color)
                        .unwrap_or(foreground);
                    if len > 0 {
                        let mut text_run = run(len, color);
                        text_run.underline = mark_at(run_start).map(|severity| UnderlineStyle {
                            thickness: px(1.),
                            color: Some(lsp::severity_color(severity)),
                            wavy: true,
                        });
                        runs.push(text_run);
                    }
                    run_start = column;
                }
            }
            let shaped = shape(display.text.clone(), &runs);
            let y = y_of(row);
            lines.push(PaintLine {
                origin: point(text_origin.x, y),
                shaped: shaped.clone(),
            });

            let number = (row + 1).to_string();
            let color = if error_rows.contains(&row) {
                lsp::severity_color(Severity::Error)
            } else if row == primary_row {
                gutter_active
            } else {
                gutter_color
            };
            let number_shaped = shape(number.clone(), &[run(number.len(), color)]);
            gutter.push(PaintLine {
                origin: point(
                    bounds.left() + px(GUTTER_PADDING) + digits_width - number_shaped.width,
                    y,
                ),
                shaped: number_shaped,
            });
            layout_lines.push(VisibleLine {
                row,
                start,
                display,
                shaped,
            });
        }
        let mut layout = LastLayout {
            text_origin: point(text_origin.x, bounds.top()),
            lines: layout_lines,
            cursor_anchor: None,
        };

        // Horizontal scrolling: keep the primary cursor in view after a command.
        let text_width = bounds.right() - text_origin.x - px(TEXT_PADDING);
        let mut scroll_x = view.scroll_x;
        if view.reveal_x {
            let head = buffer.offset_to_point(view.primary().head);
            if let Some(line) = layout.line_for_row(head.row) {
                let x = layout.x_for(line, head.column);
                let margin = px(FONT_SIZE * 4.);
                if x < scroll_x {
                    scroll_x = (x - margin).max(px(0.));
                } else if x > scroll_x + text_width - px(2.) {
                    scroll_x = x - text_width + margin;
                }
            }
        }
        let text_x = text_origin.x - scroll_x;
        layout.text_origin.x = text_x;
        for line in &mut lines {
            line.origin.x = text_x;
        }
        let text_area = Bounds::from_corners(
            point(text_origin.x - px(TEXT_PADDING), bounds.top()),
            point(bounds.right(), bounds.bottom()),
        );

        // Current line, selections, composition underline and cursors.
        let mut quads = Vec::new();
        let mut cursors = Vec::new();
        let mut current_line = None;
        if rows.contains(&primary_row) {
            current_line = Some(fill(
                Bounds::new(
                    point(bounds.left(), y_of(primary_row)),
                    size(bounds.size.width, lh),
                ),
                rgba(0xFFFFFF08),
            ));
        }
        let focused = view.focus.is_focused(window);
        let selection_color = if focused {
            rgba(0x2D5BB980)
        } else {
            rgba(0x5A5D6380)
        };
        let x_at = |offset: usize| -> Option<(usize, Pixels)> {
            let p = buffer.offset_to_point(offset);
            let line = layout.line_for_row(p.row)?;
            Some((p.row, text_x + layout.x_for(line, p.column)))
        };
        for selection in view.editor.selections() {
            if !selection.is_empty() {
                let start = buffer.offset_to_point(selection.start()).row;
                let end = buffer.offset_to_point(selection.end()).row;
                for row in start.max(rows.start)..=end.min(rows.end.saturating_sub(1)) {
                    let Some(line) = layout.line_for_row(row) else {
                        continue;
                    };
                    let x0 = if row == start {
                        x_at(selection.start()).map_or(text_x, |(_, x)| x)
                    } else {
                        text_x
                    };
                    let x1 = if row == end {
                        x_at(selection.end()).map_or(text_x, |(_, x)| x)
                    } else {
                        // Show the selected line break as a space.
                        text_x + line.shaped.width + px(FONT_SIZE * 0.5)
                    };
                    quads.push(fill(
                        Bounds::from_corners(point(x0, y_of(row)), point(x1, y_of(row) + lh)),
                        selection_color,
                    ));
                }
            }
            if focused && let Some((row, x)) = x_at(selection.head) {
                cursors.push(fill(
                    Bounds::new(point(x, y_of(row)), size(px(2.), lh)),
                    rgb(0xCED0D6),
                ));
            }
        }
        let cursor_anchor = x_at(view.primary().head)
            .map(|(row, x)| point(x - bounds.left(), y_of(row) + lh - bounds.top()));
        if let Some(marked) = &view.marked
            && let (Some((row, x0)), Some((end_row, x1))) = (x_at(marked.start), x_at(marked.end))
            && row == end_row
        {
            quads.push(fill(
                Bounds::new(point(x0, y_of(row) + lh - px(2.)), size(x1 - x0, px(1.))),
                foreground,
            ));
        }

        let overlay_text = view.perf.overlay();
        let overlay_color: Hsla = rgba(0xFFFFFF60).into();
        let overlay_shaped = shape(
            overlay_text.clone(),
            &[run(overlay_text.len(), overlay_color)],
        );
        let origin = point(
            bounds.right() - overlay_shaped.width - px(12.),
            bounds.bottom() - lh - px(4.),
        );
        let background = fill(
            Bounds::new(
                point(origin.x - px(6.), origin.y),
                size(overlay_shaped.width + px(12.), lh),
            ),
            rgba(0x1E1F22E8),
        );
        let overlay = Some((
            background,
            PaintLine {
                origin,
                shaped: overlay_shaped,
            },
        ));

        layout.cursor_anchor = cursor_anchor;
        let message = view.diagnostic_at_cursor().map(|d| {
            let text: String = d
                .message
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(160)
                .collect();
            let source = d
                .source
                .as_deref()
                .map(|s| format!("  [{s}]"))
                .unwrap_or_default();
            (format!("{text}{source}"), lsp::severity_color(d.severity))
        });
        let message = message.map(|(text, color)| {
            let shaped = shape(text.clone(), &[run(text.len(), color)]);
            let origin = point(text_origin.x, bounds.bottom() - lh - px(4.));
            let background = fill(
                Bounds::new(
                    point(origin.x - px(6.), origin.y),
                    size(shaped.width + px(12.), lh),
                ),
                rgba(0x1E1F22F0),
            );
            (background, PaintLine { origin, shaped })
        });

        let reveal_x = view.reveal_x;
        if reveal_x || scroll_x != view.scroll_x {
            self.view.update(cx, |view, _| {
                view.scroll_x = scroll_x;
                view.reveal_x = false;
            });
        }

        Prepaint {
            started,
            text_area,
            current_line,
            gutter,
            lines,
            quads,
            cursors,
            overlay,
            message,
            layout,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        let lh = CodeEditor::line_height();
        let text_area = prepaint.text_area;
        window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
            if let Some(quad) = prepaint.current_line.take() {
                window.paint_quad(quad);
            }
            for line in &prepaint.gutter {
                let _ = line
                    .shaped
                    .paint(line.origin, lh, TextAlign::Left, None, window, cx);
            }
            window.with_content_mask(
                Some(gpui_kit::ContentMask { bounds: text_area }),
                |window| {
                    for quad in prepaint.quads.drain(..) {
                        window.paint_quad(quad);
                    }
                    for line in &prepaint.lines {
                        let _ =
                            line.shaped
                                .paint(line.origin, lh, TextAlign::Left, None, window, cx);
                    }
                    for cursor in prepaint.cursors.drain(..) {
                        window.paint_quad(cursor);
                    }
                },
            );
            if let Some((background, line)) = prepaint.message.take() {
                window.paint_quad(background);
                let _ = line
                    .shaped
                    .paint(line.origin, lh, TextAlign::Left, None, window, cx);
            }
            if let Some((background, line)) = prepaint.overlay.take() {
                window.paint_quad(background);
                let _ = line
                    .shaped
                    .paint(line.origin, lh, TextAlign::Left, None, window, cx);
            }
        });
        let layout = std::mem::take(&mut prepaint.layout);
        let frame = prepaint.started.elapsed();
        self.view.update(cx, |view, _| {
            view.layout = layout;
            view.perf.record_frame(frame);
        });
    }
}
