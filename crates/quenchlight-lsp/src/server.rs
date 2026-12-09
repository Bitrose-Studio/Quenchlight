//! The language servers Quenchlight knows, where to find them and how to start
//! them.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use quenchlight_process::ProcessSpec;
use serde_json::{Value, json};

/// A supported language server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerKind {
    /// C and C++.
    Clangd,
    /// C#: Microsoft's Roslyn Language Server.
    Roslyn,
    /// Rust.
    RustAnalyzer,
    /// GDScript: the language server inside the Godot editor, over TCP.
    Godot,
}

/// How Quenchlight talks to a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// The server's stdin and stdout.
    Stdio,
    /// A TCP port on the loopback interface (Godot).
    Tcp,
}

/// The port the Godot 4 editor's language server listens on unless told
/// otherwise (Editor Settings > Network > Language Server).
pub const GODOT_DEFAULT_PORT: u16 = 6005;

impl ServerKind {
    pub const ALL: [ServerKind; 4] = [
        ServerKind::Clangd,
        ServerKind::Roslyn,
        ServerKind::RustAnalyzer,
        ServerKind::Godot,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ServerKind::Clangd => "clangd",
            ServerKind::Roslyn => "roslyn",
            ServerKind::RustAnalyzer => "rust-analyzer",
            ServerKind::Godot => "godot",
        }
    }

    pub fn transport(self) -> Transport {
        match self {
            ServerKind::Godot => Transport::Tcp,
            _ => Transport::Stdio,
        }
    }

    /// The server for a file, by extension.
    pub fn for_path(path: &Path) -> Option<ServerKind> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "c" | "cc" | "cpp" | "cxx" | "c++" | "h" | "hh" | "hpp" | "hxx" | "inl" | "ipp" => {
                Some(ServerKind::Clangd)
            }
            "cs" => Some(ServerKind::Roslyn),
            "rs" => Some(ServerKind::RustAnalyzer),
            "gd" => Some(ServerKind::Godot),
            _ => None,
        }
    }

    /// The LSP language identifier for a file this server handles.
    pub fn language_id(self, path: &Path) -> &'static str {
        match self {
            ServerKind::Clangd => match path.extension().and_then(|e| e.to_str()) {
                Some(ext) if ext.eq_ignore_ascii_case("c") => "c",
                _ => "cpp",
            },
            ServerKind::Roslyn => "csharp",
            ServerKind::RustAnalyzer => "rust",
            ServerKind::Godot => "gdscript",
        }
    }

    /// The environment variable that overrides where the server is found.
    pub fn env_var(self) -> &'static str {
        match self {
            ServerKind::Clangd => "QUENCHLIGHT_CLANGD",
            ServerKind::Roslyn => "QUENCHLIGHT_ROSLYN",
            ServerKind::RustAnalyzer => "QUENCHLIGHT_RUST_ANALYZER",
            ServerKind::Godot => "QUENCHLIGHT_GODOT",
        }
    }

    /// Find the server binary: the override variable, then `PATH`, then the
    /// places development tools usually install it.
    ///
    /// Quenchlight does not ship these servers yet (POC 3 uses what the
    /// developer has installed); see docs/decisions/0007-language-servers.md.
    pub fn locate(self) -> Result<PathBuf, LocateError> {
        self.locate_for(&std::env::current_dir().unwrap_or_default())
    }

    /// [`locate`](Self::locate) for a workspace. The root matters for
    /// rust-analyzer: its `rust-toolchain.toml` picks the toolchain.
    pub fn locate_for(self, root: &Path) -> Result<PathBuf, LocateError> {
        if let Some(path) = std::env::var_os(self.env_var()) {
            let path = PathBuf::from(path);
            return if path.is_file() {
                Ok(path)
            } else {
                Err(LocateError {
                    kind: self,
                    detail: format!(
                        "{} points to a missing file: {}",
                        self.env_var(),
                        path.display()
                    ),
                })
            };
        }
        let found = match self {
            ServerKind::Clangd => find_on_path("clangd").or_else(find_clangd_installs),
            ServerKind::RustAnalyzer => {
                rustup_which("rust-analyzer", root).or_else(|| find_on_path("rust-analyzer"))
            }
            ServerKind::Roslyn => {
                find_on_path("Microsoft.CodeAnalysis.LanguageServer").or_else(find_roslyn_installs)
            }
            // The project model picks the editor whose version matches the
            // project; this is the fallback when nothing else says.
            ServerKind::Godot => find_on_path("godot")
                .or_else(|| find_on_path("godot4"))
                .or_else(find_godot_installs),
        };
        found.ok_or_else(|| LocateError {
            kind: self,
            detail: format!(
                "not found on PATH or in known install locations; set {}",
                self.env_var()
            ),
        })
    }

    /// The command line for this server.
    pub fn process_spec(self, program: &Path, root: &Path, log_dir: &Path) -> ProcessSpec {
        let spec = ProcessSpec::new(program).cwd(root);
        match self {
            ServerKind::Clangd => spec.args([
                "--background-index",
                "--log=info",
                "--header-insertion=never",
                "--completion-style=detailed",
            ]),
            ServerKind::RustAnalyzer => spec,
            ServerKind::Roslyn => {
                let mut args: Vec<OsString> = vec![
                    "--stdio".into(),
                    "--logLevel".into(),
                    "Information".into(),
                    "--telemetryLevel".into(),
                    "off".into(),
                    "--clientProcessId".into(),
                    std::process::id().to_string().into(),
                    "--extensionLogDirectory".into(),
                ];
                args.push(log_dir.as_os_str().to_owned());
                spec.args(args)
            }
            // A headless editor for the project; the session appends
            // `--lsp-port <port>`. Godot must be able to write the project's
            // `.godot` import cache.
            ServerKind::Godot => spec
                .args(["--headless", "--editor", "--path"])
                .arg(root.as_os_str()),
        }
    }

    /// `initializationOptions` for this server.
    pub fn initialization_options(self) -> Value {
        match self {
            ServerKind::Clangd => json!({ "clangdFileStatus": true }),
            ServerKind::RustAnalyzer => json!({
                // Keep `cargo check` output in a separate target directory so
                // it does not lock the user's own builds.
                "cargo": { "targetDir": true },
                "checkOnSave": true,
            }),
            ServerKind::Roslyn | ServerKind::Godot => Value::Null,
        }
    }
}

impl fmt::Display for ServerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A server binary could not be found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocateError {
    pub kind: ServerKind,
    pub detail: String,
}

impl fmt::Display for LocateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.detail)
    }
}

impl std::error::Error for LocateError {}

/// The real binary behind a rustup proxy. Starting the proxy would put a
/// second process between Quenchlight and the server, and killing the proxy
/// can leave the server running.
fn rustup_which(name: &str, root: &Path) -> Option<PathBuf> {
    let mut command = std::process::Command::new("rustup");
    command.args(["which", name]).current_dir(root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    path.is_file().then_some(path)
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd")]
    } else {
        vec![name.to_owned()]
    };
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|candidate| candidate.is_file())
}

/// Subdirectories of `dir`, sorted so the newest version comes last.
fn sorted_subdirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort_by_key(|dir| version_key(dir));
    dirs
}

/// Sort key that orders `name-1.10.0` after `name-1.9.0`.
fn version_key(path: &Path) -> Vec<u64> {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

fn find_clangd_installs() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "clangd.exe"
    } else {
        "clangd"
    };
    let mut candidates = Vec::new();
    if cfg!(windows) {
        for base in ["C:\\Program Files", "C:\\Program Files (x86)"] {
            candidates.push(Path::new(base).join("LLVM").join("bin").join(exe));
            // Visual Studio's "C++ Clang tools" component.
            for year in sorted_subdirs(&Path::new(base).join("Microsoft Visual Studio"))
                .iter()
                .rev()
            {
                for edition in sorted_subdirs(year) {
                    candidates.push(edition.join("VC\\Tools\\Llvm\\x64\\bin").join(exe));
                }
            }
        }
    } else {
        candidates.push(PathBuf::from("/usr/bin/clangd"));
        for llvm in sorted_subdirs(Path::new("/usr/lib")).iter().rev() {
            candidates.push(llvm.join("bin").join(exe));
        }
    }
    candidates.into_iter().find(|c| c.is_file())
}

/// The `roslyn-language-server` .NET tool from nuget.org (MIT), installed with
/// `dotnet tool install`. The tool is a thin client that can relay to a shared
/// daemon; Quenchlight starts the server executable inside the package
/// directly, so that it owns the process and a crash or kill is its own.
///
/// The copy bundled in the VS Code C# extension is deliberately not used: that
/// extension's licence limits it to VS Code and Visual Studio (ADR 0007).
fn find_roslyn_installs() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "Microsoft.CodeAnalysis.LanguageServer.exe"
    } else {
        "Microsoft.CodeAnalysis.LanguageServer"
    };
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let mut roots = vec![Path::new(&home).join(".dotnet").join("tools")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(
            Path::new(&local)
                .join("Quenchlight")
                .join("tools")
                .join("roslyn"),
        );
    }
    roots
        .iter()
        .map(|root| root.join(".store").join("roslyn-language-server"))
        .find_map(|store| find_file(&store, exe, 8))
}

/// The newest Godot unpacked under Program Files (`Godot_v4.7.2-stable\
/// Godot_v4.7.2-stable_win64_console.exe`). The console variant keeps stdout
/// attached, which a headless editor needs.
fn find_godot_installs() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let base = std::env::var_os("ProgramFiles")?;
    sorted_subdirs(Path::new(&base))
        .iter()
        .rev()
        .filter(|dir| {
            dir.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().starts_with("godot"))
        })
        .find_map(|dir| {
            let mut exes: Vec<PathBuf> = std::fs::read_dir(dir)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with("_console.exe"))
                })
                .collect();
            exes.sort();
            exes.pop()
        })
}

/// The newest-version match for `name` under `dir`, at most `depth` levels down.
fn find_file(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let candidate = dir.join(name);
    if candidate.is_file() {
        return Some(candidate);
    }
    if depth == 0 {
        return None;
    }
    sorted_subdirs(dir)
        .iter()
        .rev()
        .find_map(|sub| find_file(sub, name, depth - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_for_extension() {
        assert_eq!(
            ServerKind::for_path(Path::new("a/Actor.h")),
            Some(ServerKind::Clangd)
        );
        assert_eq!(
            ServerKind::for_path(Path::new("Foo.CPP")),
            Some(ServerKind::Clangd)
        );
        assert_eq!(
            ServerKind::for_path(Path::new("x.cs")),
            Some(ServerKind::Roslyn)
        );
        assert_eq!(
            ServerKind::for_path(Path::new("lib.rs")),
            Some(ServerKind::RustAnalyzer)
        );
        assert_eq!(ServerKind::for_path(Path::new("README.md")), None);
        assert_eq!(ServerKind::Clangd.language_id(Path::new("x.c")), "c");
        assert_eq!(ServerKind::Clangd.language_id(Path::new("x.h")), "cpp");
        assert_eq!(
            ServerKind::for_path(Path::new("scripts/player.gd")),
            Some(ServerKind::Godot)
        );
        assert_eq!(ServerKind::Godot.language_id(Path::new("a.gd")), "gdscript");
        assert_eq!(ServerKind::Godot.transport(), Transport::Tcp);
        assert_eq!(ServerKind::Clangd.transport(), Transport::Stdio);
    }

    #[test]
    fn godot_starts_a_headless_editor_for_the_project() {
        let spec =
            ServerKind::Godot.process_spec(Path::new("godot"), Path::new("/p"), Path::new("/logs"));
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["--headless", "--editor", "--path", "/p"]);
    }

    #[test]
    fn newest_version_sorts_last() {
        let mut names = vec!["ext-1.10.0", "ext-1.9.2", "ext-1.9.10"];
        names.sort_by_key(|name| version_key(Path::new(name)));
        assert_eq!(names, ["ext-1.9.2", "ext-1.9.10", "ext-1.10.0"]);
    }
}
