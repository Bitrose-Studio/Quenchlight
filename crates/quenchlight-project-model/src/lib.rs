//! Common project model and the project-provider interface.
//!
//! A *project system* (CMake, Cargo, .NET, Unreal, Godot) is separate from the
//! *language* a project is written in: an Unreal project is C++, but it is
//! built by UnrealBuildTool, not CMake. Each project system has a
//! [`ProjectProvider`] that recognises its folders, reads its modules and
//! targets, and describes the tasks (build, run, clean) that its own tools
//! perform. Quenchlight never replaces those tools; it calls them.
//!
//! Detection ([`detect`]) only looks at file names and is cheap. Loading
//! ([`load`]) may run the project system's tools (`cargo metadata`, a CMake
//! configure) and must be called off the UI thread; it can be cancelled.

mod cargo;
mod cmake;
mod dotnet;
mod godot;
mod text;
mod unreal;

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use quenchlight_process::{CancelToken, ProcessSpec};

pub use crate::godot::GodotEditor;
pub use crate::unreal::UnrealEngine;

/// A project system Quenchlight understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProjectKind {
    /// An Unreal Engine project (`.uproject`), built by UnrealBuildTool.
    Unreal,
    /// A Godot 4 project (`project.godot`).
    Godot,
    /// A .NET solution or project (`.sln`, `.slnx`, `.csproj`).
    DotNet,
    /// A Cargo package or workspace (`Cargo.toml`).
    Cargo,
    /// A CMake project (`CMakeLists.txt`).
    CMake,
}

impl ProjectKind {
    pub fn name(self) -> &'static str {
        match self {
            ProjectKind::Unreal => "Unreal",
            ProjectKind::Godot => "Godot",
            ProjectKind::DotNet => ".NET",
            ProjectKind::Cargo => "Cargo",
            ProjectKind::CMake => "CMake",
        }
    }
}

impl fmt::Display for ProjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A folder a provider recognised, before anything was loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub kind: ProjectKind,
    /// The file that defines the project: `Fixture.uproject`, `Cargo.toml`.
    pub manifest: PathBuf,
}

/// A loaded project.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub kind: ProjectKind,
    pub name: String,
    /// The folder the project lives in.
    pub root: PathBuf,
    pub manifest: PathBuf,
    /// Units of code: Unreal modules, Cargo packages, .NET projects, CMake
    /// projects, Godot autoloads.
    pub modules: Vec<Module>,
    /// What can be built or run.
    pub targets: Vec<Target>,
    pub tasks: Vec<Task>,
    /// Folders that hold build output or caches, relative to `root`. Search
    /// and the file tree skip them by default.
    pub excluded: Vec<PathBuf>,
    /// The folder with `compile_commands.json` for clangd, if the project
    /// system produced one.
    pub compile_commands_dir: Option<PathBuf>,
    /// The engine, SDK or tool this project is built with, if found.
    pub toolchain: Option<Toolchain>,
    /// Things the user should know: a missing engine, a version mismatch.
    pub warnings: Vec<String>,
}

impl Project {
    /// The tasks of one kind.
    pub fn tasks_of(&self, kind: TaskKind) -> impl Iterator<Item = &Task> {
        self.tasks.iter().filter(move |task| task.kind == kind)
    }

    /// The task a plain "Build" runs: the first build task.
    pub fn default_build(&self) -> Option<&Task> {
        self.tasks_of(TaskKind::Build).next()
    }
}

/// The engine, SDK or tool that builds a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toolchain {
    pub name: String,
    pub version: Option<String>,
    pub path: PathBuf,
}

/// A unit of code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    /// The project system's own word for it: `Runtime`, `Editor`, `package`,
    /// `Exe`, `Library`.
    pub kind: String,
    /// The module's folder.
    pub path: PathBuf,
    /// Names of the modules or packages it depends on, as the project system
    /// spells them. Not all of them are part of this project.
    pub dependencies: Vec<String>,
    /// The plugin it belongs to (Unreal), if any.
    pub plugin: Option<String>,
}

/// Something that can be built or run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub kind: TargetKind,
    /// The module or package it belongs to, if the project system says.
    pub module: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TargetKind {
    Executable,
    Library,
    Test,
    Example,
    Benchmark,
    BuildScript,
    /// Unreal target types.
    Editor,
    Game,
    Client,
    Server,
    Program,
    /// A Godot scene that can be run.
    Scene,
    /// A Godot export preset.
    ExportPreset,
    Other(String),
}

impl fmt::Display for TargetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            TargetKind::Executable => "executable",
            TargetKind::Library => "library",
            TargetKind::Test => "test",
            TargetKind::Example => "example",
            TargetKind::Benchmark => "benchmark",
            TargetKind::BuildScript => "build script",
            TargetKind::Editor => "editor",
            TargetKind::Game => "game",
            TargetKind::Client => "client",
            TargetKind::Server => "server",
            TargetKind::Program => "program",
            TargetKind::Scene => "scene",
            TargetKind::ExportPreset => "export preset",
            TargetKind::Other(other) => other,
        };
        f.write_str(name)
    }
}

/// A command a project system runs for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub label: String,
    pub kind: TaskKind,
    /// The target it builds or runs, if it is for one.
    pub target: Option<String>,
    pub spec: ProcessSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskKind {
    Build,
    Run,
    Test,
    Clean,
    /// Configure or import: CMake configure, Godot import.
    Configure,
    /// Write `compile_commands.json` for clangd.
    GenerateCompileCommands,
    /// Open the project in its engine's editor.
    OpenEditor,
}

/// How to load a project.
#[derive(Debug, Clone)]
pub struct LoadOptions {
    pub cancel: CancelToken,
    /// Time limit for each tool the loader runs (`cargo metadata`, CMake).
    pub tool_timeout: Duration,
    /// Use this Unreal Engine (its root folder, the one holding `Engine`)
    /// instead of the one the project asks for.
    pub unreal_engine: Option<PathBuf>,
    /// Use this Godot editor executable.
    pub godot: Option<PathBuf>,
    /// Where CMake configures into. Default: `build` in the project folder.
    pub cmake_build_dir: Option<PathBuf>,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            cancel: CancelToken::new(),
            tool_timeout: Duration::from_secs(300),
            unreal_engine: None,
            godot: None,
            cmake_build_dir: None,
        }
    }
}

/// Why a project could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// A file could not be read.
    Io {
        path: PathBuf,
        message: String,
    },
    /// A file is not in the expected format.
    Parse {
        path: PathBuf,
        message: String,
    },
    /// A tool the loader needs failed or is missing.
    Tool {
        tool: String,
        message: String,
    },
    Cancelled,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io { path, message } => {
                write!(f, "could not read {}: {message}", path.display())
            }
            LoadError::Parse { path, message } => {
                write!(f, "could not understand {}: {message}", path.display())
            }
            LoadError::Tool { tool, message } => write!(f, "{tool}: {message}"),
            LoadError::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for LoadError {}

/// A project system: recognises its projects and loads them.
pub trait ProjectProvider: Send + Sync {
    fn kind(&self) -> ProjectKind;

    /// The manifest in `dir` if this provider recognises the folder. Looks only
    /// at the folder's own entries and runs no processes.
    fn detect(&self, dir: &Path) -> Option<PathBuf>;

    /// Read the project. May run the project system's tools.
    fn load(&self, manifest: &Path, options: &LoadOptions) -> Result<Project, LoadError>;
}

/// The built-in providers, most specific first: a folder with a `.uproject`
/// also holds a generated `.sln`, and the Unreal provider should win.
pub fn providers() -> Vec<Box<dyn ProjectProvider>> {
    vec![
        Box::new(unreal::UnrealProvider),
        Box::new(godot::GodotProvider),
        Box::new(dotnet::DotNetProvider),
        Box::new(cargo::CargoProvider),
        Box::new(cmake::CMakeProvider),
    ]
}

/// The project systems found in `dir`, most specific first.
///
/// A folder can hold more than one: a Godot project with C# scripts has a
/// `.sln` too, and a Rust crate can sit next to a `CMakeLists.txt`. The
/// solution Unreal generates is not reported, because UnrealBuildTool, not
/// MSBuild, builds an Unreal project.
pub fn detect(dir: &Path) -> Vec<Detected> {
    let mut found: Vec<Detected> = Vec::new();
    for provider in providers() {
        if let Some(manifest) = provider.detect(dir) {
            found.push(Detected {
                kind: provider.kind(),
                manifest,
            });
        }
    }
    if found.iter().any(|d| d.kind == ProjectKind::Unreal) {
        found.retain(|d| d.kind != ProjectKind::DotNet);
    }
    found
}

/// Load a detected project with the provider for its kind.
pub fn load(detected: &Detected, options: &LoadOptions) -> Result<Project, LoadError> {
    let provider = providers()
        .into_iter()
        .find(|p| p.kind() == detected.kind)
        .ok_or_else(|| LoadError::Tool {
            tool: detected.kind.name().to_owned(),
            message: "no provider".to_owned(),
        })?;
    if options.cancel.is_cancelled() {
        return Err(LoadError::Cancelled);
    }
    let plain = |path: &Option<PathBuf>| path.as_deref().map(plain_path);
    let options = LoadOptions {
        unreal_engine: plain(&options.unreal_engine),
        godot: plain(&options.godot),
        cmake_build_dir: plain(&options.cmake_build_dir),
        ..options.clone()
    };
    provider.load(&plain_path(&detected.manifest), &options)
}

/// `path` without the Windows `\\?\` prefix that `canonicalize` adds. Build
/// tools (MSBuild, batch files) fail on such paths, so none may reach a
/// task. UNC paths (`\\?\UNC\server\share`) are kept as they are.
pub fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// The folder holding `manifest`.
fn root_of(manifest: &Path) -> PathBuf {
    manifest
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The entries of `dir` whose names end with `suffix` (case-insensitive),
/// sorted for a stable choice.
fn files_with_suffix(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    let suffix = suffix.to_ascii_lowercase();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.to_ascii_lowercase().ends_with(&suffix))
        })
        .collect();
    files.sort();
    files
}

/// Read a text file, without the UTF-8 byte-order mark that Windows tools
/// (PowerShell, Visual Studio) often write and JSON parsers reject.
fn read(path: &Path) -> Result<String, LoadError> {
    std::fs::read_to_string(path)
        .map(|text| match text.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_owned(),
            None => text,
        })
        .map_err(|error| LoadError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })
}

/// A file's name without the given (case-insensitive) suffix.
fn stem_without(path: &Path, suffix: &str) -> String {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if name.len() >= suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
    {
        name[..name.len() - suffix.len()].to_owned()
    } else {
        name.to_owned()
    }
}

/// Find `name` in the folders on `PATH`, trying the Windows executable
/// extensions too.
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    std::env::split_paths(&path).find_map(|dir| {
        extensions.iter().find_map(|ext| {
            let candidate = dir.join(format!("{name}{ext}"));
            candidate.is_file().then_some(candidate)
        })
    })
}

#[cfg(test)]
pub(crate) fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/project")
        .join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_each_fixture_once() {
        for (folder, kind, manifest) in [
            ("unreal", ProjectKind::Unreal, "Fixture.uproject"),
            ("godot", ProjectKind::Godot, "project.godot"),
            ("dotnet", ProjectKind::DotNet, "Fixture.sln"),
            ("cargo", ProjectKind::Cargo, "Cargo.toml"),
            ("cmake", ProjectKind::CMake, "CMakeLists.txt"),
        ] {
            let found = detect(&fixture(folder));
            assert_eq!(found.len(), 1, "{folder}: {found:?}");
            assert_eq!(found[0].kind, kind);
            assert_eq!(
                found[0].manifest.file_name().and_then(|n| n.to_str()),
                Some(manifest)
            );
        }
    }

    #[test]
    fn unreal_hides_its_generated_solution() {
        let dir = tempdir("unreal-sln");
        std::fs::write(dir.join("Game.uproject"), "{}").expect("write");
        std::fs::write(dir.join("Game.sln"), "").expect("write");
        let found = detect(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, ProjectKind::Unreal);
    }

    #[test]
    fn godot_with_csharp_reports_both() {
        let dir = tempdir("godot-cs");
        std::fs::write(dir.join("project.godot"), "").expect("write");
        std::fs::write(dir.join("Game.sln"), "").expect("write");
        let kinds: Vec<_> = detect(&dir).into_iter().map(|d| d.kind).collect();
        assert_eq!(kinds, [ProjectKind::Godot, ProjectKind::DotNet]);
    }

    #[test]
    fn byte_order_mark_is_ignored() {
        // PowerShell's `Set-Content -Encoding utf8` writes one; serde_json
        // rejects it.
        let dir = tempdir("bom");
        let manifest = dir.join("Game.uproject");
        std::fs::write(&manifest, "\u{feff}{\"EngineAssociation\": \"\"}").expect("write");
        let detected = Detected {
            kind: ProjectKind::Unreal,
            manifest,
        };
        let project = load(&detected, &LoadOptions::default()).expect("load");
        assert_eq!(project.name, "Game");
    }

    #[test]
    fn verbatim_prefix_is_removed() {
        assert_eq!(
            plain_path(Path::new(r"\\?\E:\p\a")),
            PathBuf::from(r"E:\p\a")
        );
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\s\share")),
            PathBuf::from(r"\\?\UNC\s\share")
        );
        assert_eq!(plain_path(Path::new("/home/a")), PathBuf::from("/home/a"));
    }

    #[test]
    fn empty_folder_is_nothing() {
        assert!(detect(&tempdir("empty")).is_empty());
    }

    pub(crate) fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("quenchlight-project-model-tests")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }
}
