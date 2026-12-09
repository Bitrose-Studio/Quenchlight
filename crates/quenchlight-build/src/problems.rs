//! Compiler messages in build output.
//!
//! Two shapes cover the toolchains in Phase 0:
//!
//! - MSVC, MSBuild, `dotnet build` and UnrealBuildTool on Windows:
//!   `C:\p\a.cpp(12,5): error C2065: 'x': undeclared identifier`
//! - GCC, Clang, CMake with Ninja or Make, UBT on Linux:
//!   `src/a.cpp:12:5: error: expected ';'`
//!
//! rustc and Godot put the location on a later line; their messages are not
//! matched yet (rust-analyzer and the GDScript server report them instead).

/// How serious a compiler message is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProblemSeverity {
    Error,
    Warning,
}

/// A compiler message with its location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub severity: ProblemSeverity,
    /// `C2065`, `CS1002`, when the tool gives one.
    pub code: Option<String>,
    pub message: String,
}

/// The compiler message on `line`, if there is one.
pub fn parse_problem(line: &str) -> Option<Problem> {
    let line = line.trim();
    parse_msvc(line)
        .or_else(|| parse_gcc(line))
        .or_else(|| parse_linker(line))
}

/// MSVC linker: `Foo.cpp.obj : error LNK2019: unresolved external symbol ...`
/// or `LINK : fatal error LNK1104: cannot open file 'x.lib'`. No line number.
fn parse_linker(line: &str) -> Option<Problem> {
    let (path, rest) = line.split_once(" : ")?;
    let (severity, rest) = severity_prefix(rest)?;
    let (code, message) = rest.split_once(':')?;
    let code = code.trim();
    if path.trim().is_empty() || code.is_empty() || code.contains(' ') {
        return None;
    }
    Some(Problem {
        path: path.trim().to_owned(),
        line: None,
        column: None,
        severity,
        code: Some(code.to_owned()),
        message: strip_project_suffix(message.trim()).to_owned(),
    })
}

/// `path(line[,col]): severity [code]: message`
fn parse_msvc(line: &str) -> Option<Problem> {
    let close = line.find("): ")?;
    let open = line[..close].rfind('(')?;
    let path = line[..open].trim();
    let mut numbers = line[open + 1..close].split(',');
    let line_number = numbers.next()?.trim().parse().ok()?;
    let column = numbers.next().and_then(|c| c.trim().parse().ok());
    let rest = &line[close + 3..];
    let (severity, rest) = severity_prefix(rest)?;
    // "error C2065: message" or "error: message"
    let (code, message) = match rest.split_once(':') {
        Some((code, message)) if !code.trim().is_empty() && !code.contains(' ') => {
            (Some(code.trim().to_owned()), message)
        }
        Some(("", message)) => (None, message),
        _ => (None, rest),
    };
    if path.is_empty() {
        return None;
    }
    Some(Problem {
        path: path.to_owned(),
        line: Some(line_number),
        column,
        severity,
        code,
        message: strip_project_suffix(message.trim()).to_owned(),
    })
}

/// `path:line[:col]: severity: message`
fn parse_gcc(line: &str) -> Option<Problem> {
    for marker in [": fatal error: ", ": error: ", ": warning: "] {
        let Some(index) = line.find(marker) else {
            continue;
        };
        let location = &line[..index];
        let severity = if marker.contains("warning") {
            ProblemSeverity::Warning
        } else {
            ProblemSeverity::Error
        };
        let message = &line[index + marker.len()..];
        // Split numbers off the end, so a Windows drive letter stays in the path.
        let mut parts = location.rsplitn(3, ':');
        let last = parts.next()?;
        let middle = parts.next();
        let first = parts.next();
        let (path, line_number, column) = match (first, middle, last.parse::<u32>()) {
            (Some(path), Some(line_number), Ok(column)) if line_number.parse::<u32>().is_ok() => {
                (path, line_number.parse().ok(), Some(column))
            }
            (_, Some(_), Ok(line_number)) => (
                location
                    .rsplit_once(':')
                    .map(|(p, _)| p)
                    .unwrap_or(location),
                Some(line_number),
                None,
            ),
            _ => continue,
        };
        if path.trim().is_empty() {
            continue;
        }
        return Some(Problem {
            path: path.trim().to_owned(),
            line: line_number,
            column,
            severity,
            code: None,
            message: message.trim().to_owned(),
        });
    }
    None
}

fn severity_prefix(text: &str) -> Option<(ProblemSeverity, &str)> {
    for (prefix, severity) in [
        ("fatal error", ProblemSeverity::Error),
        ("error", ProblemSeverity::Error),
        ("warning", ProblemSeverity::Warning),
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            return Some((severity, rest.trim_start()));
        }
    }
    None
}

/// MSBuild appends ` [C:\p\App.csproj]`.
fn strip_project_suffix(message: &str) -> &str {
    match message.rfind(" [") {
        Some(index) if message.ends_with(']') => &message[..index],
        _ => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msvc_and_msbuild() {
        let problem =
            parse_problem(r"C:\p\Source\Game\A.cpp(12,5): error C2065: 'x': undeclared identifier")
                .expect("problem");
        assert_eq!(problem.path, r"C:\p\Source\Game\A.cpp");
        assert_eq!((problem.line, problem.column), (Some(12), Some(5)));
        assert_eq!(problem.code.as_deref(), Some("C2065"));
        assert_eq!(problem.message, "'x': undeclared identifier");

        let problem = parse_problem(
            r"C:\p\App\Program.cs(3,14): warning CS0168: The variable 'e' is declared but never used [C:\p\App\App.csproj]",
        )
        .expect("problem");
        assert_eq!(problem.severity, ProblemSeverity::Warning);
        assert_eq!(problem.code.as_deref(), Some("CS0168"));
        assert_eq!(
            problem.message,
            "The variable 'e' is declared but never used"
        );

        let problem =
            parse_problem(r"a.h(7): fatal error C1083: Cannot open include file").expect("problem");
        assert_eq!((problem.line, problem.column), (Some(7), None));
    }

    #[test]
    fn gcc_and_clang() {
        let problem = parse_problem("src/main.cpp:3:5: error: expected ';' after expression")
            .expect("problem");
        assert_eq!(problem.path, "src/main.cpp");
        assert_eq!((problem.line, problem.column), (Some(3), Some(5)));
        assert_eq!(problem.message, "expected ';' after expression");

        let problem =
            parse_problem("C:/p/a.cpp:10:2: warning: unused variable 'x'").expect("problem");
        assert_eq!(problem.path, "C:/p/a.cpp");
        assert_eq!(problem.severity, ProblemSeverity::Warning);

        let problem = parse_problem("lib.c:4: error: oops").expect("problem");
        assert_eq!((problem.path.as_str(), problem.line), ("lib.c", Some(4)));
    }

    #[test]
    fn msvc_linker() {
        let problem = parse_problem(
            "SimNativeGameplayTags.cpp.obj : error LNK2019: unresolved external symbol \"x\" referenced in function y",
        )
        .expect("problem");
        assert_eq!(problem.path, "SimNativeGameplayTags.cpp.obj");
        assert_eq!(problem.line, None);
        assert_eq!(problem.code.as_deref(), Some("LNK2019"));
        assert!(problem.message.starts_with("unresolved external symbol"));

        let problem = parse_problem(r"C:\p\Game.dll : fatal error LNK1120: 3 unresolved externals")
            .expect("problem");
        assert_eq!(problem.code.as_deref(), Some("LNK1120"));
        assert_eq!(problem.severity, ProblemSeverity::Error);
    }

    #[test]
    fn ordinary_lines_are_not_problems() {
        for line in [
            "Building 3 actions with 16 processes...",
            "[1/3] Compile [x64] Module.Game.cpp",
            "error: could not compile `fixture` (bin \"app\") due to 1 previous error",
            "Result: Succeeded",
            "warning: unused manifest key",
        ] {
            assert_eq!(parse_problem(line), None, "{line}");
        }
    }
}
