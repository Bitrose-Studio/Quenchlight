//! Positions in a buffer, other than byte offsets.

/// A row and column, with the column counted in UTF-8 bytes from the start of
/// the line. This is the coordinate system Tree-sitter uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub const fn new(row: usize, column: usize) -> Self {
        Self { row, column }
    }
}

/// A line and character, with the character counted in UTF-16 code units.
/// This is the Language Server Protocol's default `Position` encoding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Utf16Point {
    pub line: usize,
    pub character: usize,
}

impl Utf16Point {
    pub const fn new(line: usize, character: usize) -> Self {
        Self { line, character }
    }
}
