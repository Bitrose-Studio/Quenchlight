//! The code editor's use of language services: keeping the server's copy of
//! the file in sync, diagnostics, the completion menu and go-to-definition.
//!
//! Everything goes through the [`LanguageHub`]; requests are polled on a short
//! timer, so the editor never waits for a server.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, Styled as _, Subscription, Window, div, px, rgb,
};
use quenchlight_buffer::Change;
use quenchlight_editor::Selection;
use quenchlight_language::{
    CompletionEntry, CompletionRequest, DefinitionRequest, FileDiagnostic, Severity, coalesce,
    same_file,
};

use super::{CodeEditor, mono_font};
use crate::language_hub::{HubEvent, LanguageHub};

/// How often a view checks for answers while it has requests in flight.
const REQUEST_POLL: Duration = Duration::from_millis(8);
/// Rows the completion menu shows at once.
const MENU_ROWS: usize = 12;

pub(super) struct LspLink {
    hub: Entity<LanguageHub>,
    path: PathBuf,
    pub(super) diagnostics: Vec<FileDiagnostic>,
    menu: Option<CompletionMenu>,
    completion: Option<(CompletionRequest, usize)>,
    definition: Option<DefinitionRequest>,
    polling: bool,
    _subscriptions: Vec<Subscription>,
}

struct CompletionMenu {
    entries: Vec<CompletionEntry>,
    /// Where the word being completed starts.
    word_start: usize,
    /// Indexes into `entries` that match the typed prefix, best first.
    visible: Vec<usize>,
    selected: usize,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Entries matching `prefix`: prefix matches first, then substring matches,
/// each in the server's sort order.
fn filter(entries: &[CompletionEntry], prefix: &str) -> Vec<usize> {
    let prefix = prefix.to_lowercase();
    let mut matches: Vec<(u8, &str, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| {
            let key = entry
                .filter_text
                .as_deref()
                .unwrap_or(&entry.label)
                .to_lowercase();
            let rank = if key.starts_with(&prefix) {
                0
            } else if key.contains(&prefix) {
                1
            } else {
                return None;
            };
            let order = entry.sort_text.as_deref().unwrap_or(&entry.label);
            Some((rank, order, i))
        })
        .collect();
    matches.sort();
    matches.into_iter().map(|(_, _, i)| i).collect()
}

impl CodeEditor {
    /// Connect the view to language services, if a server handles the file.
    pub(super) fn attach_language(
        &mut self,
        hub: Entity<LanguageHub>,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        if !path.is_file() {
            return;
        }
        let text = self.editor.buffer().text();
        if !hub.update(cx, |hub, cx| hub.open(path, &text, cx)) {
            return;
        }
        let file = path.to_owned();
        let diagnostics = cx.subscribe(&hub, move |this, hub, event: &HubEvent, cx| {
            if let HubEvent::Diagnostics(changed) = event
                && same_file(changed, &file)
                && let Some(link) = &mut this.lsp
            {
                link.diagnostics = hub.read(cx).service().diagnostics(&link.path);
                cx.notify();
            }
        });
        let release = cx.on_release({
            let hub = hub.clone();
            let path = path.to_owned();
            move |_, cx| {
                hub.update(cx, |hub, _| hub.service_mut().close(&path));
            }
        });
        self.lsp = Some(LspLink {
            hub,
            path: path.to_owned(),
            diagnostics: Vec::new(),
            menu: None,
            completion: None,
            definition: None,
            polling: false,
            _subscriptions: vec![diagnostics, release],
        });
    }

    /// Send the edits of one command to the server and move the existing
    /// diagnostics with the text until fresh ones arrive.
    pub(super) fn sync_language(&mut self, changes: &[Change], cx: &mut Context<Self>) {
        let Some(link) = &mut self.lsp else { return };
        let Some(edit) = coalesce(changes) else {
            return;
        };
        let text = self.editor.buffer().text_in(edit.new.clone());
        let path = link.path.clone();
        let old = edit.old.clone();
        link.hub
            .update(cx, |hub, _| hub.service_mut().change(&path, &[(old, text)]));

        let delta = edit.new.end as isize - edit.old.end as isize;
        let shift = |offset: usize| -> usize {
            if offset <= edit.old.start {
                offset
            } else if offset >= edit.old.end {
                (offset as isize + delta).max(0) as usize
            } else {
                edit.new.end
            }
        };
        for diagnostic in &mut link.diagnostics {
            let start = shift(diagnostic.range.start);
            let end = shift(diagnostic.range.end).max(start);
            diagnostic.range = start..end;
        }
    }

    /// The diagnostic to describe for the primary cursor: one touching it,
    /// else the most severe on its line.
    pub(super) fn diagnostic_at_cursor(&self) -> Option<&FileDiagnostic> {
        let link = self.lsp.as_ref()?;
        let head = self.primary().head;
        let buffer = self.editor.buffer();
        let row = buffer.offset_to_point(head).row;
        let line = buffer.line_start(row)..buffer.line_end(row);
        link.diagnostics
            .iter()
            .filter(|d| d.range.start <= head && head <= d.range.end)
            .min_by_key(|d| d.severity)
            .or_else(|| {
                link.diagnostics
                    .iter()
                    .filter(|d| d.range.start <= line.end && d.range.end >= line.start)
                    .min_by_key(|d| d.severity)
            })
    }

    fn word_start(&self, offset: usize) -> usize {
        let buffer = self.editor.buffer();
        let row = buffer.offset_to_point(offset).row;
        let line_start = buffer.line_start(row);
        let before = buffer.text_in(line_start..offset);
        let word_len: usize = before
            .chars()
            .rev()
            .take_while(|c| is_word(*c))
            .map(char::len_utf8)
            .sum();
        offset - word_len
    }

    /// Ask for completions at the primary cursor.
    pub(super) fn request_completion(&mut self, cx: &mut Context<Self>) {
        if self.editor.selections().len() != 1 {
            return;
        }
        let head = self.primary().head;
        let word_start = self.word_start(head);
        let Some(link) = &mut self.lsp else { return };
        if let Some((stale, _)) = link.completion.take() {
            stale.cancel();
        }
        let request = link.hub.read(cx).service().completion(&link.path, head);
        if let Some(request) = request {
            link.completion = Some((request, word_start));
            self.ensure_polling(cx);
        }
    }

    /// After typing: open the menu on `.`, `->` or `::`.
    pub(super) fn after_typing(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.lsp.is_none() || self.editor.selections().len() != 1 {
            return;
        }
        let head = self.primary().head;
        let before = self.editor.buffer().text_in(head.saturating_sub(2)..head);
        if text == "." || (text == ">" && before == "->") || (text == ":" && before == "::") {
            self.request_completion(cx);
        }
    }

    pub(super) fn menu_open(&self) -> bool {
        self.lsp.as_ref().is_some_and(|l| l.menu.is_some())
    }

    pub(super) fn close_menu(&mut self) {
        if let Some(link) = &mut self.lsp {
            link.menu = None;
            if let Some((request, _)) = link.completion.take() {
                request.cancel();
            }
        }
    }

    /// Refilter the menu after the text or cursor moved; close it when the
    /// cursor has left the word being completed.
    pub(super) fn update_menu(&mut self) {
        let Some(link) = &self.lsp else { return };
        let Some(menu) = &link.menu else { return };
        let head = self.primary().head;
        let word_start = menu.word_start;
        let keep = self.editor.selections().len() == 1
            && head >= word_start
            && self
                .editor
                .buffer()
                .text_in(word_start..head)
                .chars()
                .all(is_word);
        if !keep {
            self.close_menu();
            return;
        }
        let prefix = self.editor.buffer().text_in(word_start..head);
        if let Some(menu) = self.lsp.as_mut().and_then(|l| l.menu.as_mut()) {
            menu.visible = filter(&menu.entries, &prefix);
            menu.selected = 0;
            if menu.visible.is_empty() {
                self.close_menu();
            }
        }
    }

    pub(super) fn menu_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(menu) = self.lsp.as_mut().and_then(|l| l.menu.as_mut()) {
            let len = menu.visible.len() as isize;
            if len > 0 {
                menu.selected = (menu.selected as isize + delta).rem_euclid(len) as usize;
            }
            cx.notify();
        }
    }

    /// Insert the selected entry in place of the word being completed.
    pub(super) fn menu_accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.lsp.as_mut().and_then(|l| l.menu.take()) else {
            return;
        };
        let Some(entry) = menu
            .visible
            .get(menu.selected)
            .and_then(|&i| menu.entries.get(i))
        else {
            return;
        };
        let head = self.primary().head;
        let text = entry.insert_text.clone();
        let start = menu.word_start.min(head);
        self.command(window, cx, |e| {
            e.set_selections([Selection::new(start, head)]);
            e.insert(&text);
        });
    }

    fn select_menu_row(&mut self, row: usize) {
        if let Some(menu) = self.lsp.as_mut().and_then(|l| l.menu.as_mut())
            && row < menu.visible.len()
        {
            menu.selected = row;
        }
    }

    /// Ask where the symbol at the primary cursor is defined.
    pub(super) fn go_to_definition(&mut self, cx: &mut Context<Self>) {
        let head = self.primary().head;
        let Some(link) = &mut self.lsp else { return };
        if let Some(stale) = link.definition.take() {
            stale.cancel();
        }
        link.definition = link.hub.read(cx).service().definition(&link.path, head);
        if link.definition.is_some() {
            self.ensure_polling(cx);
        }
    }

    fn ensure_polling(&mut self, cx: &mut Context<Self>) {
        let Some(link) = &mut self.lsp else { return };
        if link.polling {
            return;
        }
        link.polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REQUEST_POLL).await;
                match this.update(cx, |this, cx| this.poll_requests(cx)) {
                    Ok(true) => {}
                    _ => break,
                }
            }
        })
        .detach();
    }

    /// Handle answers that have arrived. Returns whether any request is
    /// still in flight.
    fn poll_requests(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(link) = &mut self.lsp else {
            return false;
        };
        let service = link.hub.read(cx).service();

        let mut completed = None;
        if let Some((request, word_start)) = &link.completion
            && let Some(result) = service.poll_completion(request)
        {
            completed = Some((result, *word_start));
        }
        let mut targets = None;
        if let Some(request) = &link.definition
            && let Some(result) = service.poll_definition(request)
        {
            targets = Some(result);
        }

        if let Some((result, word_start)) = completed {
            link.completion = None;
            match result {
                Ok(entries) if !entries.is_empty() => {
                    link.menu = Some(CompletionMenu {
                        entries,
                        word_start,
                        visible: Vec::new(),
                        selected: 0,
                    });
                    self.update_menu();
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => tracing::debug!(target: "quenchlight::lsp", "completion: {error}"),
            }
        }
        if let Some(result) = targets {
            if let Some(link) = &mut self.lsp {
                link.definition = None;
            }
            match result {
                Ok(targets) => self.go_to(targets.into_iter().next(), cx),
                Err(error) => tracing::debug!(target: "quenchlight::lsp", "definition: {error}"),
            }
        }

        let Some(link) = &mut self.lsp else {
            return false;
        };
        let pending = link.completion.is_some() || link.definition.is_some();
        if !pending {
            link.polling = false;
        }
        pending
    }

    fn go_to(&mut self, target: Option<quenchlight_language::Target>, cx: &mut Context<Self>) {
        let Some(target) = target else {
            tracing::info!(target: "quenchlight::lsp", "no definition found");
            return;
        };
        let Some(link) = &self.lsp else { return };
        if same_file(&target.path, &link.path) {
            self.reveal(target.range, cx);
        } else {
            let hub = link.hub.clone();
            hub.update(cx, |hub, cx| {
                hub.open_location(target.path, target.range, cx)
            });
        }
    }

    /// Select `range` and scroll it into view.
    pub fn reveal(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let buffer = self.editor.buffer();
        let start = buffer.floor_char_boundary(range.start.min(buffer.len()));
        let end = buffer
            .floor_char_boundary(range.end.min(buffer.len()))
            .max(start);
        self.close_menu();
        self.editor.set_selections([Selection::new(start, end)]);
        // Centre the target line at the next layout, when the view knows
        // its height (a tab opened for this has none yet).
        self.center_row = Some(self.editor.buffer().offset_to_point(start).row);
        self.reveal_x = true;
        cx.notify();
    }

    /// The completion menu, placed under the cursor.
    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.lsp.as_ref()?.menu.as_ref()?;
        let anchor: Point<Pixels> = self.layout.cursor_anchor?;
        let first = menu.selected.saturating_sub(MENU_ROWS - 1);
        let rows = menu
            .visible
            .iter()
            .enumerate()
            .skip(first)
            .take(MENU_ROWS)
            .filter_map(|(row, &i)| {
                let entry = menu.entries.get(i)?;
                let mut line = div()
                    .flex()
                    .gap_3()
                    .px_2()
                    .whitespace_nowrap()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.select_menu_row(row);
                            this.menu_accept(window, cx);
                        }),
                    )
                    .child(div().text_color(rgb(0xDFE1E5)).child(entry.label.clone()));
                if let Some(detail) = &entry.detail {
                    let detail: String = detail.chars().take(60).collect();
                    line = line.child(div().text_color(rgb(0x868A91)).child(detail));
                }
                if row == menu.selected {
                    line = line.bg(rgb(0x2E436E));
                }
                Some(line)
            });
        Some(
            div()
                .absolute()
                .left(anchor.x)
                .top(anchor.y)
                .flex()
                .flex_col()
                .py_1()
                .min_w(px(220.))
                .max_w(px(640.))
                .bg(rgb(0x2B2D30))
                .border_1()
                .border_color(rgb(0x43454A))
                .rounded_md()
                .font(mono_font())
                .text_size(px(13.))
                .children(rows)
                .into_any_element(),
        )
    }
}

/// The underline colour for a severity.
pub(super) fn severity_color(severity: Severity) -> gpui_kit::Hsla {
    match severity {
        Severity::Error => rgb(0xF75464).into(),
        Severity::Warning => rgb(0xE0B84C).into(),
        Severity::Information => rgb(0x5FA8E8).into(),
        Severity::Hint => rgb(0x868A91).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: &str, sort: &str) -> CompletionEntry {
        CompletionEntry {
            label: label.into(),
            detail: None,
            kind: None,
            insert_text: label.into(),
            replace: None,
            sort_text: Some(sort.into()),
            filter_text: None,
        }
    }

    #[test]
    fn prefix_matches_come_first() {
        let entries = [
            entry("GetType", "1"),
            entry("Greet", "2"),
            entry("ToString", "0"),
        ];
        let order: Vec<&str> = filter(&entries, "g")
            .into_iter()
            .map(|i| entries[i].label.as_str())
            .collect();
        assert_eq!(order, ["GetType", "Greet", "ToString"]);
        assert_eq!(filter(&entries, "str").len(), 1);
        assert_eq!(filter(&entries, "").len(), 3);
    }
}
