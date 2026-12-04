//! Unreal Engine macro masking.
//!
//! Tree-sitter's C++ grammar cannot see through Unreal's macros: a single
//! `class ENGINE_API AActor` or `UCLASS(...)` turns a whole header into one
//! error node, so highlighting degrades and every keystroke re-parses the file.
//! The parser therefore reads a masked view of the text, in which export macros
//! (`*_API`) and reflection macros with their arguments are replaced by spaces.
//! Line breaks are kept and every byte keeps its offset, so tree positions need
//! no translation.

use std::ops::Range;

/// Reflection and boilerplate macros that take a parenthesised argument list
/// and are not valid C++ to a parser that does not expand them.
const REFLECTION_MACROS: &[&str] = &[
    "UCLASS",
    "USTRUCT",
    "UENUM",
    "UINTERFACE",
    "UPROPERTY",
    "UFUNCTION",
    "UPARAM",
    "UMETA",
    "UDELEGATE",
    "GENERATED_BODY",
    "GENERATED_UCLASS_BODY",
    "GENERATED_USTRUCT_BODY",
    "GENERATED_UINTERFACE_BODY",
    "GENERATED_IINTERFACE_BODY",
    "UE_DEPRECATED",
    "UE_DEPRECATED_FORGAME",
];

/// Byte ranges to hide from the parser, sorted and non-overlapping.
pub fn mask_ranges(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => i = skip_line(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_block_comment(bytes, i),
            b'"' | b'\'' => i = skip_string(bytes, i),
            b if is_ident_start(b) => {
                let start = i;
                while i < bytes.len() && is_ident_char(bytes[i]) {
                    i += 1;
                }
                // Not part of a longer identifier (we only get here at a word start).
                let word = &text[start..i];
                if is_export_macro(word) {
                    ranges.push(start..i);
                } else if REFLECTION_MACROS.contains(&word) || is_declare_macro(word) {
                    let mut j = i;
                    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                        j += 1;
                    }
                    if bytes.get(j) == Some(&b'(') {
                        match matching_paren(bytes, j) {
                            Some(end) => {
                                ranges.push(start..end + 1);
                                i = end + 1;
                            }
                            // Unbalanced while typing: hide just the name.
                            None => ranges.push(start..i),
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    ranges
}

/// `text` with `ranges` replaced by spaces, keeping line breaks.
pub fn apply_mask(text: &str, ranges: &[Range<usize>]) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for range in ranges {
        for b in &mut bytes[range.clone()] {
            if *b != b'\n' && *b != b'\r' {
                *b = b' ';
            }
        }
    }
    // Only whole identifiers and balanced macro calls are masked, and the
    // replacement is ASCII, so the result is still valid UTF-8.
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())
}

/// `DECLARE_DYNAMIC_MULTICAST_DELEGATE_OneParam`, `DECLARE_LOG_CATEGORY_EXTERN`
/// and the rest of the `DECLARE_*` family: declarations written as macro calls.
fn is_declare_macro(word: &str) -> bool {
    word.starts_with("DECLARE_") && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_export_macro(word: &str) -> bool {
    word.len() > 4
        && word.ends_with("_API")
        && word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_line(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn skip_block_comment(bytes: &[u8], mut i: usize) -> usize {
    i += 2;
    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
        i += 1;
    }
    (i + 2).min(bytes.len())
}

fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() && bytes[i] != quote && bytes[i] != b'\n' {
        if bytes[i] == b'\\' {
            i += 1;
        }
        i += 1;
    }
    (i + 1).min(bytes.len())
}

/// The index of the `)` matching the `(` at `open`, skipping strings and comments.
fn matching_paren(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'"' | b'\'' => {
                i = skip_string(bytes, i);
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i = skip_line(bytes, i);
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = skip_block_comment(bytes, i);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(text: &str) -> String {
        apply_mask(text, &mask_ranges(text))
    }

    #[test]
    fn hides_export_and_reflection_macros() {
        let src = "UCLASS(Blueprintable, meta=(Name=\"a)b\"))\nclass ENGINE_API AActor : public UObject\n{\n\tGENERATED_BODY()\n};";
        let out = masked(src);
        assert_eq!(out.len(), src.len());
        assert_eq!(out.matches('\n').count(), src.matches('\n').count());
        assert!(
            !out.contains("UCLASS")
                && !out.contains("ENGINE_API")
                && !out.contains("GENERATED_BODY")
        );
        assert!(out.contains("class") && out.contains("AActor : public UObject"));
    }

    #[test]
    fn keeps_line_breaks_inside_multiline_arguments() {
        let src = "UPROPERTY(EditAnywhere,\r\n\tCategory=\"X\")\r\nint32 Health;";
        let out = masked(src);
        assert_eq!(out.len(), src.len());
        assert!(out.contains("\r\n") && out.ends_with("int32 Health;"));
    }

    #[test]
    fn ignores_macros_in_comments_strings_and_longer_names() {
        let src = "// UCLASS()\nconst char* s = \"ENGINE_API\";\nint MY_UCLASS(); int X_API_Y;";
        assert_eq!(masked(src), src);
    }

    #[test]
    fn unbalanced_macro_hides_only_its_name() {
        let src = "UPROPERTY(EditAnywhere\nint32 X;";
        let out = masked(src);
        assert!(out.starts_with("         (EditAnywhere"));
    }
}
