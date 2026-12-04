//! Tree-sitter integration: incremental parsing and highlighting.
//!
//! Syntax only, never semantics: language servers provide meaning. The tree is
//! kept in step with a [`Buffer`] by replaying the buffer's [`Change`]s and
//! re-parsing incrementally.
//!
//! C++ is parsed through an Unreal-aware mask (see [`unreal`]): export and
//! reflection macros are hidden from the parser, byte for byte, so Unreal
//! headers parse as ordinary C++.

pub mod unreal;

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use quenchlight_buffer::{Buffer, Change};
use tree_sitter::{InputEdit, Parser, Query, QueryCursor, StreamingIterator as _, Tree};

/// Languages with a built-in grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    Cpp,
    CSharp,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::Rust, Language::Cpp, Language::CSharp];

    /// The language for a file, by extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Some(Self::Rust),
            "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "inl" | "ipp" => {
                Some(Self::Cpp)
            }
            "cs" => Some(Self::CSharp),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Cpp => "C++",
            Self::CSharp => "C#",
        }
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
        }
    }

    fn highlights_source(self) -> String {
        match self {
            Self::Rust => tree_sitter_rust::HIGHLIGHTS_QUERY.to_owned(),
            // The C++ query extends the C one; C++ patterns go first so the
            // more specific capture wins.
            Self::Cpp => format!(
                "{}\n{}",
                tree_sitter_cpp::HIGHLIGHT_QUERY,
                tree_sitter_c::HIGHLIGHT_QUERY
            ),
            Self::CSharp => tree_sitter_c_sharp::HIGHLIGHTS_QUERY.to_owned(),
        }
    }

    /// Whether the parser reads the Unreal macro mask instead of the raw text.
    fn uses_unreal_mask(self) -> bool {
        self == Self::Cpp
    }

    /// The compiled highlight query, built once per language.
    fn highlights(self) -> Result<&'static Highlights, SyntaxError> {
        static CACHE: [OnceLock<Result<Highlights, SyntaxError>>; 3] =
            [OnceLock::new(), OnceLock::new(), OnceLock::new()];
        let slot = &CACHE[self as usize];
        slot.get_or_init(|| Highlights::new(self))
            .as_ref()
            .map_err(Clone::clone)
    }
}

/// Why syntax support could not be set up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntaxError {
    /// The grammar is incompatible with this Tree-sitter version.
    Grammar { language: Language, message: String },
    /// The bundled highlight query does not compile.
    Query { language: Language, message: String },
    /// Parsing was cancelled or failed.
    Parse { language: Language },
}

impl std::fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Grammar { language, message } => {
                write!(f, "{} grammar cannot be loaded: {message}", language.name())
            }
            Self::Query { language, message } => {
                write!(
                    f,
                    "{} highlight query is invalid: {message}",
                    language.name()
                )
            }
            Self::Parse { language } => write!(f, "{} parse failed", language.name()),
        }
    }
}

impl std::error::Error for SyntaxError {}

/// What a highlighted span is, independent of any theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightKind {
    Keyword,
    Function,
    Type,
    String,
    Number,
    Comment,
    Constant,
    Variable,
    Property,
    /// Attributes, and Unreal export and reflection macros.
    Attribute,
    Operator,
    Punctuation,
    Label,
    Other,
}

impl HighlightKind {
    /// Map a Tree-sitter capture name (`function.method`, `string.special`)
    /// to a kind, by its first component.
    fn from_capture(name: &str) -> Self {
        match name.split('.').next().unwrap_or(name) {
            "keyword" | "conditional" | "repeat" | "include" | "exception" | "storageclass" => {
                Self::Keyword
            }
            "function" | "method" | "constructor" => Self::Function,
            "type" | "namespace" | "module" => Self::Type,
            "string" | "character" | "escape" => Self::String,
            "number" | "float" => Self::Number,
            "comment" => Self::Comment,
            "constant" | "boolean" => Self::Constant,
            "variable" | "parameter" => Self::Variable,
            "property" | "field" => Self::Property,
            "attribute" | "annotation" | "tag" => Self::Attribute,
            "operator" => Self::Operator,
            "punctuation" | "delimiter" => Self::Punctuation,
            "label" => Self::Label,
            _ => Self::Other,
        }
    }
}

/// A highlighted byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub kind: HighlightKind,
}

struct Highlights {
    query: Query,
    kinds: Vec<HighlightKind>,
}

impl Highlights {
    fn new(language: Language) -> Result<Self, SyntaxError> {
        let query =
            Query::new(&language.grammar(), &language.highlights_source()).map_err(|e| {
                SyntaxError::Query {
                    language,
                    message: e.to_string(),
                }
            })?;
        let kinds = query
            .capture_names()
            .iter()
            .map(|name| HighlightKind::from_capture(name))
            .collect();
        Ok(Self { query, kinds })
    }
}

/// What the parser reads: the buffer itself, or a masked copy of it.
#[derive(Debug, Default)]
struct Masked {
    ranges: Vec<Range<usize>>,
    text: String,
}

/// A parsed syntax tree for one buffer.
pub struct SyntaxTree {
    language: Language,
    parser: Parser,
    tree: Tree,
    masked: Option<Masked>,
}

impl std::fmt::Debug for SyntaxTree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyntaxTree")
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl SyntaxTree {
    /// Parse the whole buffer.
    pub fn parse(language: Language, buffer: &Buffer) -> Result<Self, SyntaxError> {
        let mut parser = Parser::new();
        parser
            .set_language(&language.grammar())
            .map_err(|e| SyntaxError::Grammar {
                language,
                message: e.to_string(),
            })?;
        let masked = language.uses_unreal_mask().then(|| mask(buffer));
        let tree = parse_source(&mut parser, buffer, masked.as_ref(), None)
            .ok_or(SyntaxError::Parse { language })?;
        Ok(Self {
            language,
            parser,
            tree,
            masked,
        })
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// Bring the tree up to date after the buffer changed. `changes` must be
    /// every change since the last update, in order, and `buffer` the result.
    pub fn update(&mut self, buffer: &Buffer, changes: &[Change]) -> Result<(), SyntaxError> {
        if changes.is_empty() {
            return Ok(());
        }
        for change in changes {
            self.tree.edit(&input_edit(change));
        }
        if let Some(old) = self.masked.take() {
            let new = mask(buffer);
            // Text whose masking changed (for example a macro call whose
            // closing parenthesis was just typed) must be re-read too, even
            // outside the edited ranges.
            let shifted = shift_ranges(old.ranges, changes);
            for range in coverage_difference(&shifted, &new.ranges) {
                let start = buffer.offset_to_point(range.start);
                let end = buffer.offset_to_point(range.end);
                self.tree.edit(&input_edit(&Change {
                    start: range.start,
                    old_end: range.end,
                    new_end: range.end,
                    start_point: start,
                    old_end_point: end,
                    new_end_point: end,
                }));
            }
            self.masked = Some(new);
        }
        self.tree = parse_source(
            &mut self.parser,
            buffer,
            self.masked.as_ref(),
            Some(&self.tree),
        )
        .ok_or(SyntaxError::Parse {
            language: self.language,
        })?;
        Ok(())
    }

    /// Whether the tree contains syntax errors.
    pub fn has_errors(&self) -> bool {
        self.tree.root_node().has_error()
    }

    /// Byte ranges of the outermost error and missing nodes.
    pub fn error_ranges(&self) -> Vec<Range<usize>> {
        fn visit(node: tree_sitter::Node<'_>, out: &mut Vec<Range<usize>>) {
            if node.is_error() || node.is_missing() {
                out.push(node.byte_range());
                return;
            }
            if !node.has_error() {
                return;
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                visit(child, out);
            }
        }
        let mut ranges = Vec::new();
        visit(self.tree.root_node(), &mut ranges);
        ranges
    }

    /// The tree as an S-expression, for tests and debugging.
    pub fn to_sexp(&self) -> String {
        self.tree.root_node().to_sexp()
    }

    /// Highlighted spans overlapping `range`, sorted by start. Where spans
    /// overlap, the outer one comes first.
    pub fn highlights(
        &self,
        buffer: &Buffer,
        range: Range<usize>,
    ) -> Result<Vec<HighlightSpan>, SyntaxError> {
        let highlights = self.language.highlights()?;
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(range.clone());
        // Predicates such as `#match?` read node text through this provider,
        // from the same text the parser saw.
        let masked = self.masked.as_ref();
        let text = |node: tree_sitter::Node<'_>| {
            let bytes = match masked {
                Some(m) => m.text.as_bytes()[node.byte_range()].to_vec(),
                None => buffer.text_in(node.byte_range()).into_bytes(),
            };
            std::iter::once(bytes)
        };
        let mut captures = cursor.captures(&highlights.query, self.tree.root_node(), text);
        let mut spans: Vec<HighlightSpan> = Vec::new();
        let mut last_node = None;
        while let Some((m, index)) = captures.next() {
            let capture = m.captures()[*index];
            // The first pattern to capture a node wins, as in tree-sitter-highlight.
            if last_node == Some(capture.node.id()) {
                continue;
            }
            last_node = Some(capture.node.id());
            let kind = highlights.kinds[capture.index as usize];
            if kind != HighlightKind::Other {
                spans.push(HighlightSpan {
                    range: capture.node.byte_range(),
                    kind,
                });
            }
        }
        if let Some(masked) = masked {
            spans.extend(
                masked
                    .ranges
                    .iter()
                    .filter(|r| r.end > range.start && r.start < range.end)
                    .map(|r| HighlightSpan {
                        range: r.clone(),
                        kind: HighlightKind::Attribute,
                    }),
            );
        }
        spans.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));
        Ok(spans)
    }
}

fn mask(buffer: &Buffer) -> Masked {
    let text = buffer.text();
    let ranges = unreal::mask_ranges(&text);
    let text = unreal::apply_mask(&text, &ranges);
    Masked { ranges, text }
}

fn parse_source(
    parser: &mut Parser,
    buffer: &Buffer,
    masked: Option<&Masked>,
    old: Option<&Tree>,
) -> Option<Tree> {
    match masked {
        Some(masked) => {
            let bytes = masked.text.as_bytes();
            let mut read = |offset: usize, _: tree_sitter::Point| -> &[u8] {
                bytes.get(offset..).unwrap_or(&[])
            };
            parser.parse_with_options(&mut read, old, None)
        }
        None => {
            // Read the rope chunk by chunk; nothing is copied.
            let mut read = |offset: usize, _: tree_sitter::Point| -> &[u8] {
                if offset >= buffer.len() {
                    return &[];
                }
                let (chunk, start) = buffer.chunk_at(offset);
                &chunk.as_bytes()[offset - start..]
            };
            parser.parse_with_options(&mut read, old, None)
        }
    }
}

/// Move ranges recorded before `changes` into the coordinates after them.
/// A range touched by a change grows or shrinks to cover the change's result,
/// so the difference check below re-reads it.
fn shift_ranges(ranges: Vec<Range<usize>>, changes: &[Change]) -> Vec<Range<usize>> {
    let mut ranges = ranges;
    for change in changes {
        let delta = change.new_end as isize - change.old_end as isize;
        for r in &mut ranges {
            if r.start >= change.old_end {
                r.start = r.start.saturating_add_signed(delta);
                r.end = r.end.saturating_add_signed(delta);
            } else if r.end > change.start {
                r.start = r.start.min(change.start);
                r.end = if r.end >= change.old_end {
                    r.end.saturating_add_signed(delta)
                } else {
                    change.new_end
                }
                .max(change.new_end);
            }
        }
    }
    ranges
}

/// The parts covered by exactly one of two sorted range lists.
fn coverage_difference(a: &[Range<usize>], b: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut points: Vec<(usize, i32, i32)> = Vec::new();
    for r in a.iter().filter(|r| !r.is_empty()) {
        points.push((r.start, 1, 0));
        points.push((r.end, -1, 0));
    }
    for r in b.iter().filter(|r| !r.is_empty()) {
        points.push((r.start, 0, 1));
        points.push((r.end, 0, -1));
    }
    points.sort_unstable();
    let (mut in_a, mut in_b) = (0, 0);
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut open: Option<usize> = None;
    for (at, da, db) in points {
        in_a += da;
        in_b += db;
        let differs = (in_a > 0) != (in_b > 0);
        match (differs, open) {
            (true, None) => open = Some(at),
            (false, Some(start)) => {
                if at > start {
                    match out.last_mut() {
                        Some(last) if last.end == start => last.end = at,
                        _ => out.push(start..at),
                    }
                }
                open = None;
            }
            _ => {}
        }
    }
    out
}

fn input_edit(change: &Change) -> InputEdit {
    let point = |p: quenchlight_buffer::Point| tree_sitter::Point::new(p.row, p.column);
    InputEdit {
        start_byte: change.start,
        old_end_byte: change.old_end,
        new_end_byte: change.new_end,
        start_position: point(change.start_point),
        old_end_position: point(change.old_end_point),
        new_end_position: point(change.new_end_point),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quenchlight_buffer::Merge;

    fn parse(language: Language, text: &str) -> (Buffer, SyntaxTree) {
        let buffer = Buffer::from_text(text);
        let tree = match SyntaxTree::parse(language, &buffer) {
            Ok(tree) => tree,
            Err(err) => panic!("{err}"),
        };
        (buffer, tree)
    }

    fn edit(buffer: &mut Buffer, tree: &mut SyntaxTree, range: Range<usize>, text: &str) {
        let changes = match buffer.edit([(range, text)], Merge::No) {
            Ok(c) => c,
            Err(err) => panic!("{err}"),
        };
        assert!(tree.update(buffer, &changes).is_ok());
    }

    fn kinds_of(tree: &SyntaxTree, buffer: &Buffer, word: &str) -> Vec<HighlightKind> {
        let text = buffer.text();
        let Some(start) = text.find(word) else {
            panic!("{word} not found");
        };
        let range = start..start + word.len();
        match tree.highlights(buffer, 0..buffer.len()) {
            Ok(spans) => spans
                .into_iter()
                .filter(|s| s.range == range)
                .map(|s| s.kind)
                .collect(),
            Err(err) => panic!("{err}"),
        }
    }

    #[test]
    fn every_bundled_highlight_query_compiles() {
        for language in Language::ALL {
            assert!(language.highlights().is_ok(), "{}", language.name());
        }
    }

    #[test]
    fn languages_from_file_extensions() {
        assert_eq!(
            Language::from_path(Path::new("a/Player.CPP")),
            Some(Language::Cpp)
        );
        assert_eq!(
            Language::from_path(Path::new("Player.h")),
            Some(Language::Cpp)
        );
        assert_eq!(
            Language::from_path(Path::new("Game.Build.cs")),
            Some(Language::CSharp)
        );
        assert_eq!(
            Language::from_path(Path::new("main.rs")),
            Some(Language::Rust)
        );
        assert_eq!(Language::from_path(Path::new("README.md")), None);
    }

    #[test]
    fn highlights_rust() {
        let (buffer, tree) = parse(Language::Rust, "fn main() { let s = \"hi\"; } // done");
        assert!(!tree.has_errors());
        assert!(kinds_of(&tree, &buffer, "fn").contains(&HighlightKind::Keyword));
        assert!(kinds_of(&tree, &buffer, "main").contains(&HighlightKind::Function));
        assert!(kinds_of(&tree, &buffer, "\"hi\"").contains(&HighlightKind::String));
        assert!(kinds_of(&tree, &buffer, "// done").contains(&HighlightKind::Comment));
    }

    #[test]
    fn highlights_cpp_and_csharp() {
        let (buffer, tree) = parse(
            Language::Cpp,
            "class APlayer : public ACharacter { void Tick(float Dt) override; int x = 42; };",
        );
        assert!(!tree.has_errors());
        assert!(kinds_of(&tree, &buffer, "class").contains(&HighlightKind::Keyword));
        // From the C base query.
        assert!(kinds_of(&tree, &buffer, "42").contains(&HighlightKind::Number));
        let (buffer, tree) = parse(
            Language::CSharp,
            "public class Game : ModuleRules { string Name = \"x\"; }",
        );
        assert!(!tree.has_errors());
        assert!(kinds_of(&tree, &buffer, "class").contains(&HighlightKind::Keyword));
        assert!(kinds_of(&tree, &buffer, "\"x\"").contains(&HighlightKind::String));
    }

    const UNREAL_HEADER: &str = "#pragma once\n\
        UCLASS(Blueprintable, meta=(DisplayName=\"Player\"))\n\
        class GAME_API APlayer : public ACharacter\n{\n\tGENERATED_BODY()\n\
        public:\n\tUPROPERTY(EditAnywhere, Category=\"Stats\")\n\tfloat Health = 100.f;\n\n\
        \tUFUNCTION(BlueprintCallable)\n\tvoid Heal(float Amount);\n};\n";

    #[test]
    fn unreal_header_parses_without_errors() {
        let (buffer, tree) = parse(Language::Cpp, UNREAL_HEADER);
        assert!(!tree.has_errors(), "{:?}", tree.error_ranges());
        assert!(kinds_of(&tree, &buffer, "GAME_API").contains(&HighlightKind::Attribute));
        assert!(kinds_of(&tree, &buffer, "GENERATED_BODY()").contains(&HighlightKind::Attribute));
    }

    #[test]
    fn incremental_update_matches_a_fresh_parse() {
        let (mut buffer, mut tree) = parse(Language::Rust, "fn a() {}\nfn b() {}\n");
        edit(&mut buffer, &mut tree, 3..3, "lpha");
        edit(&mut buffer, &mut tree, 14..14, "let x = 1; ");
        edit(&mut buffer, &mut tree, 0..0, "// é🎮\r\n");
        let (_, fresh) = parse(Language::Rust, &buffer.text());
        assert_eq!(tree.to_sexp(), fresh.to_sexp());
        // Undo produces changes too.
        let Some((_, changes)) = buffer.undo() else {
            panic!("nothing to undo")
        };
        assert!(tree.update(&buffer, &changes).is_ok());
        let (_, fresh) = parse(Language::Rust, &buffer.text());
        assert_eq!(tree.to_sexp(), fresh.to_sexp());
    }

    /// Typing a macro call character by character changes the mask outside
    /// the typed range (when the closing parenthesis arrives); the tree must
    /// still match a fresh parse at every step.
    #[test]
    fn typing_unreal_macros_matches_a_fresh_parse() {
        let base = "class GAME_API AThing : public AActor\n{\n\tint32 X;\n};\n";
        let (mut buffer, mut tree) = parse(Language::Cpp, base);
        let insert_at = base.find("\tint32").unwrap_or(0);
        let typed = "\tUPROPERTY(EditAnywhere, meta=(ClampMin=\"0\"))\n";
        for (i, ch) in typed.char_indices() {
            let at = insert_at + i;
            edit(&mut buffer, &mut tree, at..at, &ch.to_string());
            let (_, fresh) = parse(Language::Cpp, &buffer.text());
            assert_eq!(
                tree.to_sexp(),
                fresh.to_sexp(),
                "after typing {:?}",
                &typed[..=i]
            );
        }
        assert!(!tree.has_errors());
        // Deleting the closing parenthesis un-masks the arguments again.
        let close = buffer.text().rfind("))").map_or(0, |i| i + 1);
        edit(&mut buffer, &mut tree, close..close + 1, "");
        let (_, fresh) = parse(Language::Cpp, &buffer.text());
        assert_eq!(tree.to_sexp(), fresh.to_sexp());
    }

    #[test]
    fn highlights_are_limited_to_the_requested_range() {
        let text = "fn a() {}\n".repeat(100);
        let (buffer, tree) = parse(Language::Rust, &text);
        let line = 10 * 50..10 * 51;
        let spans = match tree.highlights(&buffer, line.clone()) {
            Ok(spans) => spans,
            Err(err) => panic!("{err}"),
        };
        assert!(!spans.is_empty());
        assert!(
            spans
                .iter()
                .all(|s| s.range.end > line.start && s.range.start < line.end)
        );
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn coverage_difference_finds_changed_regions() {
        assert_eq!(
            coverage_difference(&[0..5], &[0..5]),
            Vec::<Range<usize>>::new()
        );
        assert_eq!(coverage_difference(&[0..5], &[0..8]), vec![5..8]);
        assert_eq!(coverage_difference(&[2..4], &[]), vec![2..4]);
        assert_eq!(coverage_difference(&[0..2, 6..8], &[0..8]), vec![2..6]);
    }
}
