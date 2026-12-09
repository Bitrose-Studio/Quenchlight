//! Godot 4 projects (`project.godot`) and the Godot editor that runs them.
//!
//! Godot has no separate build step for GDScript: the editor executable runs
//! the project, imports its assets and exports it. The project names the
//! engine version it was made with (`config/features`), and the editor used
//! should match it, so this provider also finds installed editors.

use std::path::{Path, PathBuf};
use std::time::Duration;

use quenchlight_process::{CancelToken, ProcessSpec, run_captured};

use crate::text::{ConfigFile, quoted_strings};
use crate::{
    LoadError, LoadOptions, Module, Project, ProjectKind, ProjectProvider, Target, TargetKind,
    Task, TaskKind, Toolchain, files_with_suffix, find_on_path, read, root_of,
};

#[derive(Debug)]
pub struct GodotProvider;

impl ProjectProvider for GodotProvider {
    fn kind(&self) -> ProjectKind {
        ProjectKind::Godot
    }

    fn detect(&self, dir: &Path) -> Option<PathBuf> {
        let manifest = dir.join("project.godot");
        manifest.is_file().then_some(manifest)
    }

    fn load(&self, manifest: &Path, options: &LoadOptions) -> Result<Project, LoadError> {
        load(manifest, options)
    }
}

/// An installed Godot editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GodotEditor {
    pub path: PathBuf,
    /// `(major, minor, patch)`, if known.
    pub version: Option<(u32, u32, u32)>,
}

impl GodotEditor {
    pub fn version_text(&self) -> String {
        match self.version {
            Some((major, minor, patch)) => format!("{major}.{minor}.{patch}"),
            None => "unknown version".to_owned(),
        }
    }

    /// Whether this editor is the `major.minor` a project asks for.
    pub fn matches(&self, wanted: (u32, u32)) -> bool {
        self.version
            .is_some_and(|(major, minor, _)| (major, minor) == wanted)
    }

    /// The executable to run with piped output. On Windows the editor is a
    /// GUI program, and Godot ships a `_console` twin that keeps stdout and
    /// stderr attached; use it when it is there.
    pub fn console_path(&self) -> PathBuf {
        if cfg!(windows)
            && let Some(name) = self.path.file_stem().and_then(|n| n.to_str())
            && !name.ends_with("_console")
        {
            let console = self.path.with_file_name(format!("{name}_console.exe"));
            if console.is_file() {
                return console;
            }
        }
        self.path.clone()
    }

    /// The editor at `path`. Reads the version from the file name
    /// (`Godot_v4.7.2-stable_win64.exe`), or asks the executable.
    pub fn at(path: &Path) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        let name = path.file_name()?.to_str()?;
        let version = version_from_file_name(name).or_else(|| version_from_executable(path));
        Some(Self {
            path: path.to_path_buf(),
            version,
        })
    }

    /// Every editor in the usual places: `QUENCHLIGHT_GODOT`, `PATH`, and the
    /// folders people unpack Godot into. Newest first.
    pub fn installed() -> Vec<GodotEditor> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(path) = std::env::var_os("QUENCHLIGHT_GODOT") {
            candidates.push(PathBuf::from(path));
        }
        for name in ["godot", "godot4", "Godot"] {
            candidates.extend(find_on_path(name));
        }
        let mut folders: Vec<PathBuf> = Vec::new();
        if cfg!(windows) {
            for var in ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"] {
                if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
                    folders.push(base.clone());
                    folders.push(base.join("Programs"));
                }
            }
        } else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            folders.push(home.join(".local/bin"));
            folders.push(home.join("Applications"));
            folders.push(PathBuf::from("/opt"));
            folders.push(PathBuf::from("/usr/local/bin"));
            folders.push(PathBuf::from("/usr/bin"));
        }
        for folder in folders {
            candidates.extend(executables_in(&folder));
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() && is_godot_name(&entry.file_name().to_string_lossy()) {
                    candidates.extend(executables_in(&path));
                }
            }
        }

        let mut editors: Vec<GodotEditor> = Vec::new();
        for path in candidates {
            let is_console = path
                .file_stem()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("_console"));
            if is_console || editors.iter().any(|e| e.path == path) {
                continue;
            }
            if let Some(editor) = GodotEditor::at(&path) {
                editors.push(editor);
            }
        }
        editors.sort_by_key(|e| std::cmp::Reverse(e.version));
        editors
    }
}

fn is_godot_name(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("godot")
}

/// Godot executables directly in `dir`.
fn executables_in(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            let lower = name.to_ascii_lowercase();
            path.is_file()
                && is_godot_name(name)
                && if cfg!(windows) {
                    lower.ends_with(".exe")
                } else {
                    !lower.contains('.') || lower.ends_with(".x86_64") || lower.ends_with(".arm64")
                }
                && !lower.contains("mono_") // a C# build's data folder
        })
        .collect();
    found.sort();
    found
}

/// `Godot_v4.7.2-stable_win64.exe` -> `(4, 7, 2)`; `Godot_v4.3-stable` -> `(4, 3, 0)`.
fn version_from_file_name(name: &str) -> Option<(u32, u32, u32)> {
    let lower = name.to_ascii_lowercase();
    let start = lower.find("_v")? + 2;
    parse_version(&lower[start..])
}

/// `4.7.2.stable.official.ed1daf0bf` -> `(4, 7, 2)`.
fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .take_while(|part| !part.is_empty())
        .map(|part| part.parse::<u32>().ok());
    let major = numbers.next()??;
    let minor = numbers.next()??;
    let patch = numbers.next().flatten().unwrap_or(0);
    Some((major, minor, patch))
}

fn version_from_executable(path: &Path) -> Option<(u32, u32, u32)> {
    let editor = GodotEditor {
        path: path.to_path_buf(),
        version: None,
    };
    let spec = ProcessSpec::new(editor.console_path()).arg("--version");
    let captured = run_captured(&spec, &CancelToken::new(), Some(Duration::from_secs(10))).ok()?;
    captured
        .stdout
        .lines()
        .find_map(|line| parse_version(line.trim()))
}

fn load(manifest: &Path, options: &LoadOptions) -> Result<Project, LoadError> {
    let root = root_of(manifest);
    let config = ConfigFile::parse(&read(manifest)?);
    let name = config
        .string("application", "config/name")
        .filter(|n| !n.is_empty())
        .or_else(|| root.file_name().and_then(|n| n.to_str()).map(str::to_owned))
        .unwrap_or_else(|| "Godot project".to_owned());
    // The first feature that is a version number: "4.7".
    let wanted = config
        .get("application", "config/features")
        .map(quoted_strings)
        .unwrap_or_default()
        .iter()
        .find_map(|feature| {
            let (major, minor, _) = parse_version(feature)?;
            Some((major, minor))
        });

    let mut warnings = Vec::new();
    let editor = match &options.godot {
        Some(path) => {
            let editor = GodotEditor::at(path);
            if editor.is_none() {
                warnings.push(format!("no Godot editor at {}", path.display()));
            }
            editor
        }
        None => {
            let installed = GodotEditor::installed();
            let matching = wanted.and_then(|w| installed.iter().find(|e| e.matches(w)).cloned());
            match (matching, wanted) {
                (Some(editor), _) => Some(editor),
                (None, Some((major, minor))) => {
                    if installed.is_empty() {
                        warnings.push(format!("Godot {major}.{minor} is not installed"));
                    } else {
                        let found: Vec<String> =
                            installed.iter().map(GodotEditor::version_text).collect();
                        warnings.push(format!(
                            "Godot {major}.{minor} is not installed; found {}",
                            found.join(", ")
                        ));
                    }
                    None
                }
                (None, None) => {
                    if !installed.is_empty() {
                        warnings.push(
                            "project.godot names no engine version; using the newest Godot found"
                                .to_owned(),
                        );
                    }
                    installed.into_iter().next()
                }
            }
        }
    };
    if let (Some(editor), Some((major, minor))) = (&editor, wanted)
        && !editor.matches((major, minor))
    {
        warnings.push(format!(
            "the project is for Godot {major}.{minor}; using {} at {}",
            editor.version_text(),
            editor.path.display()
        ));
    }

    let modules: Vec<Module> = config
        .section("autoload")
        .map(|(name, value)| {
            let script = quoted_strings(value).into_iter().next().unwrap_or_default();
            let script = script.trim_start_matches('*');
            Module {
                name: name.to_owned(),
                kind: "autoload".to_owned(),
                path: res_path(&root, script),
                dependencies: Vec::new(),
                plugin: None,
            }
        })
        .collect();

    let mut targets = Vec::new();
    if let Some(scene) = config.string("application", "run/main_scene") {
        targets.push(Target {
            name: scene,
            kind: TargetKind::Scene,
            module: None,
        });
    }
    let presets = export_presets(&root);
    for (preset, _) in &presets {
        targets.push(Target {
            name: preset.clone(),
            kind: TargetKind::ExportPreset,
            module: None,
        });
    }
    let csharp = !files_with_suffix(&root, ".csproj").is_empty();
    if csharp {
        warnings.push("C# scripts are built by the .NET project next to project.godot".to_owned());
    }

    let tasks = editor
        .as_ref()
        .map(|editor| tasks(editor, &root, &presets, csharp))
        .unwrap_or_default();

    Ok(Project {
        kind: ProjectKind::Godot,
        name,
        root: root.clone(),
        manifest: manifest.to_path_buf(),
        modules,
        targets,
        tasks,
        excluded: vec![PathBuf::from(".godot")],
        compile_commands_dir: None,
        toolchain: editor.map(|editor| Toolchain {
            name: "Godot".to_owned(),
            version: Some(editor.version_text()),
            path: editor.path,
        }),
        warnings,
    })
}

fn tasks(
    editor: &GodotEditor,
    root: &Path,
    presets: &[(String, String)],
    csharp: bool,
) -> Vec<Task> {
    let program = editor.console_path();
    let path_args = |extra: &[&str]| {
        let mut spec = ProcessSpec::new(&program).args(extra.iter().copied());
        spec = spec.arg("--path").arg(root.as_os_str()).cwd(root);
        spec
    };
    let mut tasks = vec![Task {
        // Godot's closest thing to a build: import every asset and quit.
        label: "Import project".to_owned(),
        kind: TaskKind::Build,
        target: None,
        spec: path_args(if csharp {
            &["--headless", "--build-solutions", "--import"]
        } else {
            &["--headless", "--import"]
        }),
    }];
    for (preset, export_path) in presets {
        tasks.push(Task {
            label: format!("Export {preset} (debug)"),
            kind: TaskKind::Build,
            target: Some(preset.clone()),
            spec: path_args(&["--headless", "--export-debug", preset, export_path]),
        });
    }
    tasks.push(Task {
        label: "Run project".to_owned(),
        kind: TaskKind::Run,
        target: None,
        spec: path_args(&[]),
    });
    tasks.push(Task {
        label: "Open in Godot editor".to_owned(),
        kind: TaskKind::OpenEditor,
        target: None,
        spec: ProcessSpec::new(&editor.path)
            .args(["--editor", "--path"])
            .arg(root.as_os_str())
            .cwd(root),
    });
    tasks
}

/// `(name, export_path)` of each preset in `export_presets.cfg`.
fn export_presets(root: &Path) -> Vec<(String, String)> {
    let Ok(text) = read(&root.join("export_presets.cfg")) else {
        return Vec::new();
    };
    let config = ConfigFile::parse(&text);
    config
        .sections()
        .into_iter()
        .filter(|s| s.starts_with("preset.") && !s.ends_with(".options"))
        .filter_map(|section| {
            let name = config.string(section, "name")?;
            let path = config.string(section, "export_path").unwrap_or_default();
            Some((name, path))
        })
        .collect()
}

/// `res://scripts/a.gd` -> `<root>/scripts/a.gd`.
fn res_path(root: &Path, resource: &str) -> PathBuf {
    match resource.strip_prefix("res://") {
        Some(relative) => root.join(relative),
        None => PathBuf::from(resource),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    #[test]
    fn reads_the_fixture() {
        let manifest = fixture("godot").join("project.godot");
        let options = LoadOptions {
            godot: Some(PathBuf::from("/no/such/godot")),
            ..LoadOptions::default()
        };
        let project = load(&manifest, &options).expect("load");
        assert_eq!(project.name, "Quenchlight Fixture");
        assert_eq!(project.modules.len(), 1);
        assert_eq!(project.modules[0].name, "Settings");
        assert!(project.modules[0].path.ends_with("scripts/settings.gd"));
        let targets: Vec<(&str, &TargetKind)> = project
            .targets
            .iter()
            .map(|t| (t.name.as_str(), &t.kind))
            .collect();
        assert_eq!(
            targets,
            [
                ("res://main.tscn", &TargetKind::Scene),
                ("Windows Desktop", &TargetKind::ExportPreset),
                ("Linux", &TargetKind::ExportPreset),
            ]
        );
        assert!(project.tasks.is_empty());
        assert_eq!(project.excluded, [PathBuf::from(".godot")]);
    }

    #[test]
    fn tasks_use_the_editor() {
        let editor = GodotEditor {
            path: PathBuf::from("/bin/godot"),
            version: Some((4, 7, 2)),
        };
        let presets = [("Linux".to_owned(), "build/game".to_owned())];
        let tasks = tasks(&editor, Path::new("/p"), &presets, false);
        let kinds: Vec<TaskKind> = tasks.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            [
                TaskKind::Build,
                TaskKind::Build,
                TaskKind::Run,
                TaskKind::OpenEditor
            ]
        );
        let import: Vec<String> = tasks[0]
            .spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(import, ["--headless", "--import", "--path", "/p"]);
    }

    #[test]
    fn versions() {
        assert_eq!(
            version_from_file_name("Godot_v4.7.2-stable_win64.exe"),
            Some((4, 7, 2))
        );
        assert_eq!(
            version_from_file_name("Godot_v4.3-stable_linux.x86_64"),
            Some((4, 3, 0))
        );
        assert_eq!(version_from_file_name("godot"), None);
        assert_eq!(
            parse_version("4.7.2.stable.official.ed1daf0bf"),
            Some((4, 7, 2))
        );
    }
}
