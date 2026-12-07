//! Unreal Engine projects: `.uproject` and `.uplugin` descriptors, `*.Target.cs`
//! and `*.Build.cs` rules, and the installed engine that builds them.
//!
//! UnrealBuildTool (UBT) is authoritative: the build rules are C# programs,
//! and only UBT can evaluate them fully. This provider reads what it can from
//! the files (module names and types, target types, the dependency lists
//! written as string literals) so the project shows up instantly, and leaves
//! building, and the exact compiler flags for clangd, to UBT
//! (`-Mode=GenerateClangDatabase`, see docs/decisions/0008).

use std::path::{Path, PathBuf};

use quenchlight_process::ProcessSpec;
use serde_json::Value;

use crate::text::{quoted_strings, strip_comments};
use crate::{
    LoadError, LoadOptions, Module, Project, ProjectKind, ProjectProvider, Target, TargetKind,
    Task, TaskKind, Toolchain, files_with_suffix, read, root_of, stem_without,
};

#[derive(Debug)]
pub struct UnrealProvider;

impl ProjectProvider for UnrealProvider {
    fn kind(&self) -> ProjectKind {
        ProjectKind::Unreal
    }

    fn detect(&self, dir: &Path) -> Option<PathBuf> {
        files_with_suffix(dir, ".uproject").into_iter().next()
    }

    fn load(&self, manifest: &Path, options: &LoadOptions) -> Result<Project, LoadError> {
        load(manifest, options)
    }
}

/// An installed Unreal Engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnrealEngine {
    /// The folder that holds `Engine`.
    pub root: PathBuf,
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl UnrealEngine {
    /// Read the engine at `root` from `Engine/Build/Build.version`.
    pub fn at(root: &Path) -> Option<Self> {
        let text = read(&root.join("Engine/Build/Build.version")).ok()?;
        let json: Value = serde_json::from_str(&text).ok()?;
        let number = |key: &str| json.get(key).and_then(Value::as_u64).map(|n| n as u32);
        Some(Self {
            root: root.to_path_buf(),
            major: number("MajorVersion")?,
            minor: number("MinorVersion")?,
            patch: number("PatchVersion").unwrap_or(0),
        })
    }

    pub fn version(&self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.patch)
    }

    /// Whether this engine is the `major.minor` a project asks for.
    pub fn matches(&self, association: &str) -> bool {
        parse_major_minor(association) == Some((self.major, self.minor))
    }

    /// The UBT wrapper script for this OS.
    pub fn build_script(&self, name: &str) -> PathBuf {
        let batch = self.root.join("Engine").join("Build").join("BatchFiles");
        if cfg!(windows) {
            batch.join(format!("{name}.bat"))
        } else if cfg!(target_os = "macos") {
            batch.join("Mac").join(format!("{name}.sh"))
        } else {
            batch.join("Linux").join(format!("{name}.sh"))
        }
    }

    pub fn editor_executable(&self) -> PathBuf {
        let binaries = self.root.join("Engine").join("Binaries");
        if cfg!(windows) {
            binaries.join("Win64").join("UnrealEditor.exe")
        } else if cfg!(target_os = "macos") {
            binaries.join("Mac/UnrealEditor.app/Contents/MacOS/UnrealEditor")
        } else {
            binaries.join("Linux").join("UnrealEditor")
        }
    }

    /// Every engine installed in the usual places, newest first.
    pub fn installed() -> Vec<UnrealEngine> {
        let mut roots = launcher_install_locations();
        roots.extend(registered_builds().into_iter().map(|(_, path)| path));
        if cfg!(windows) {
            for base in program_files() {
                let epic = base.join("Epic Games");
                for entry in std::fs::read_dir(&epic).into_iter().flatten().flatten() {
                    let name = entry.file_name();
                    if name.to_string_lossy().starts_with("UE_") {
                        roots.push(entry.path());
                    }
                }
            }
        }
        let mut engines: Vec<UnrealEngine> = Vec::new();
        for root in roots {
            if let Some(engine) = UnrealEngine::at(&root)
                && !engines.iter().any(|e| same_path(&e.root, &engine.root))
            {
                engines.push(engine);
            }
        }
        engines.sort_by(|a, b| {
            (b.major, b.minor, b.patch)
                .cmp(&(a.major, a.minor, a.patch))
                .then_with(|| a.root.cmp(&b.root))
        });
        engines
    }
}

/// The platform name UBT uses for the machine Quenchlight runs on.
pub fn host_platform() -> &'static str {
    if cfg!(windows) {
        "Win64"
    } else if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "Linux"
    }
}

fn load(manifest: &Path, options: &LoadOptions) -> Result<Project, LoadError> {
    let root = root_of(manifest);
    let text = read(manifest)?;
    let descriptor: Value = serde_json::from_str(&text).map_err(|error| LoadError::Parse {
        path: manifest.to_path_buf(),
        message: error.to_string(),
    })?;
    let name = stem_without(manifest, ".uproject");
    let association = descriptor
        .get("EngineAssociation")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    let mut warnings = Vec::new();
    let mut modules = descriptor_modules(&descriptor, &root.join("Source"), None);
    for plugin in find_plugins(&root.join("Plugins")) {
        match read(&plugin)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        {
            Some(plugin_descriptor) => {
                let plugin_root = root_of(&plugin);
                let plugin_name = stem_without(&plugin, ".uplugin");
                modules.extend(descriptor_modules(
                    &plugin_descriptor,
                    &plugin_root.join("Source"),
                    Some(&plugin_name),
                ));
            }
            None => warnings.push(format!("could not read plugin {}", plugin.display())),
        }
    }
    for module in &mut modules {
        let rules = module.path.join(format!("{}.Build.cs", module.name));
        match std::fs::read_to_string(&rules) {
            Ok(rules) => module.dependencies = rule_dependencies(&rules),
            Err(_) => warnings.push(format!(
                "module {} has no {}.Build.cs at {}",
                module.name,
                module.name,
                module.path.display()
            )),
        }
    }

    let mut targets: Vec<Target> = files_with_suffix(&root.join("Source"), ".Target.cs")
        .iter()
        .map(|path| Target {
            name: stem_without(path, ".Target.cs"),
            kind: std::fs::read_to_string(path)
                .map(|t| target_type(&t))
                .unwrap_or(TargetKind::Other("unknown".into())),
            module: None,
        })
        .collect();
    // Editor first: it is what developers build most.
    targets.sort_by_key(|t| match t.kind {
        TargetKind::Editor => 0,
        TargetKind::Game => 1,
        TargetKind::Client => 2,
        TargetKind::Server => 3,
        _ => 4,
    });
    if targets.is_empty() {
        warnings.push("no *.Target.cs in Source: this is a Blueprint-only project".to_owned());
    }

    let engine = match &options.unreal_engine {
        Some(path) => {
            let engine = UnrealEngine::at(path);
            if engine.is_none() {
                warnings.push(format!(
                    "{} is not an Unreal Engine folder (no Engine/Build/Build.version)",
                    path.display()
                ));
            }
            engine
        }
        None => find_engine(&association, &root),
    };
    match &engine {
        Some(engine) if !association.is_empty() && is_version(&association) => {
            if !engine.matches(&association) {
                warnings.push(format!(
                    "the project is for Unreal Engine {association}; building with {} at {}",
                    engine.version(),
                    engine.root.display()
                ));
            }
        }
        Some(_) => {}
        None => {
            let installed: Vec<String> = UnrealEngine::installed()
                .iter()
                .map(UnrealEngine::version)
                .collect();
            warnings.push(format!(
                "Unreal Engine {} is not installed{}",
                if association.is_empty() {
                    "(no EngineAssociation)".to_owned()
                } else {
                    association.clone()
                },
                if installed.is_empty() {
                    String::new()
                } else {
                    format!("; found {}", installed.join(", "))
                }
            ));
        }
    }

    let tasks = engine
        .as_ref()
        .map(|engine| tasks(engine, manifest, &root, &targets))
        .unwrap_or_default();

    let mut excluded: Vec<PathBuf> = ["Binaries", "Intermediate", "Saved", "DerivedDataCache"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    for module in modules.iter().filter(|m| m.plugin.is_some()) {
        // Plugins/<Name>/Source/<Module> -> Plugins/<Name>
        if let Some(plugin_root) = module.path.parent().and_then(Path::parent)
            && let Ok(relative) = plugin_root.strip_prefix(&root)
        {
            for folder in ["Binaries", "Intermediate"] {
                let path = relative.join(folder);
                if !excluded.contains(&path) {
                    excluded.push(path);
                }
            }
        }
    }

    Ok(Project {
        kind: ProjectKind::Unreal,
        name,
        root: root.clone(),
        manifest: manifest.to_path_buf(),
        modules,
        targets,
        tasks,
        excluded,
        compile_commands_dir: root.join("compile_commands.json").is_file().then_some(root),
        toolchain: engine.map(|engine| Toolchain {
            name: "Unreal Engine".to_owned(),
            version: Some(engine.version()),
            path: engine.root,
        }),
        warnings,
    })
}

fn tasks(engine: &UnrealEngine, manifest: &Path, root: &Path, targets: &[Target]) -> Vec<Task> {
    let platform = host_platform();
    let project_arg = format!("-Project={}", manifest.display());
    let mut tasks = Vec::new();
    for target in targets {
        tasks.push(Task {
            label: format!("Build {} ({platform} Development)", target.name),
            kind: TaskKind::Build,
            target: Some(target.name.clone()),
            spec: ProcessSpec::new(engine.build_script("Build"))
                .args([
                    target.name.as_str(),
                    platform,
                    "Development",
                    &project_arg,
                    "-WaitMutex",
                ])
                .cwd(root),
        });
    }
    for target in targets {
        tasks.push(Task {
            label: format!("Clean {}", target.name),
            kind: TaskKind::Clean,
            target: Some(target.name.clone()),
            spec: ProcessSpec::new(engine.build_script("Clean"))
                .args([
                    target.name.as_str(),
                    platform,
                    "Development",
                    &project_arg,
                    "-WaitMutex",
                ])
                .cwd(root),
        });
    }
    if let Some(target) = targets
        .iter()
        .find(|t| t.kind == TargetKind::Editor)
        .or(targets.first())
    {
        tasks.push(Task {
            label: format!("Generate compile_commands.json ({})", target.name),
            kind: TaskKind::GenerateCompileCommands,
            target: Some(target.name.clone()),
            spec: ProcessSpec::new(engine.build_script("Build"))
                .args([
                    "-Mode=GenerateClangDatabase".to_owned(),
                    project_arg.clone(),
                    target.name.clone(),
                    platform.to_owned(),
                    "Development".to_owned(),
                    format!("-OutputDir={}", root.display()),
                    "-WaitMutex".to_owned(),
                ])
                .cwd(root),
        });
    }
    tasks.push(Task {
        label: "Open in Unreal Editor".to_owned(),
        kind: TaskKind::OpenEditor,
        target: None,
        spec: ProcessSpec::new(engine.editor_executable())
            .arg(manifest.as_os_str())
            .cwd(root),
    });
    tasks
}

/// The modules a `.uproject` or `.uplugin` declares.
fn descriptor_modules(descriptor: &Value, source: &Path, plugin: Option<&str>) -> Vec<Module> {
    descriptor
        .get("Modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|module| {
            let name = module.get("Name")?.as_str()?.to_owned();
            let kind = module
                .get("Type")
                .and_then(Value::as_str)
                .unwrap_or("Runtime")
                .to_owned();
            Some(Module {
                path: source.join(&name),
                name,
                kind,
                dependencies: Vec::new(),
                plugin: plugin.map(str::to_owned),
            })
        })
        .collect()
}

/// `.uplugin` files under `Plugins`, at any depth (plugins may be grouped in
/// folders), without descending into a plugin's own folders.
fn find_plugins(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(dir.to_path_buf(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        let plugins = files_with_suffix(&dir, ".uplugin");
        if !plugins.is_empty() {
            found.extend(plugins);
            continue;
        }
        if depth >= 4 {
            continue;
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let skip = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.') || n == "Binaries" || n == "Intermediate");
            if path.is_dir() && !skip {
                pending.push((path, depth + 1));
            }
        }
    }
    found.sort();
    found
}

/// Module names a `*.Build.cs` lists in `PublicDependencyModuleNames` and
/// `PrivateDependencyModuleNames`, when they are written as string literals.
/// Names computed in code are not seen; UBT is the authority for those.
pub fn rule_dependencies(rules: &str) -> Vec<String> {
    let rules = strip_comments(rules);
    let mut names = Vec::new();
    for list in [
        "PublicDependencyModuleNames",
        "PrivateDependencyModuleNames",
    ] {
        let mut rest = rules.as_str();
        while let Some(index) = rest.find(list) {
            rest = &rest[index + list.len()..];
            let end = rest.find(';').unwrap_or(rest.len());
            for name in quoted_strings(&rest[..end]) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            rest = &rest[end..];
        }
    }
    names
}

/// The `Type = TargetType.X` of a `*.Target.cs`.
pub fn target_type(rules: &str) -> TargetKind {
    let rules = strip_comments(rules);
    let Some(index) = rules.find("TargetType.") else {
        return TargetKind::Other("unknown".into());
    };
    let name: String = rules[index + "TargetType.".len()..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    match name.as_str() {
        "Editor" => TargetKind::Editor,
        "Game" => TargetKind::Game,
        "Client" => TargetKind::Client,
        "Server" => TargetKind::Server,
        "Program" => TargetKind::Program,
        other => TargetKind::Other(other.to_owned()),
    }
}

/// The engine a project's `EngineAssociation` names.
///
/// - `5.7`: an installed engine of that version (Epic Games Launcher).
/// - A GUID: a source build registered on this machine.
/// - Empty: the project sits inside an engine tree; use that engine.
fn find_engine(association: &str, project_root: &Path) -> Option<UnrealEngine> {
    if association.is_empty() {
        return project_root.ancestors().skip(1).find_map(UnrealEngine::at);
    }
    if is_version(association) {
        return UnrealEngine::installed()
            .into_iter()
            .find(|e| e.matches(association));
    }
    let wanted = association.trim_matches(['{', '}']);
    registered_builds()
        .into_iter()
        .find(|(id, _)| id.trim_matches(['{', '}']).eq_ignore_ascii_case(wanted))
        .and_then(|(_, path)| UnrealEngine::at(&path))
}

fn is_version(text: &str) -> bool {
    parse_major_minor(text).is_some()
}

fn parse_major_minor(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Install folders the Epic Games Launcher recorded (Windows).
fn launcher_install_locations() -> Vec<PathBuf> {
    let Some(data) = std::env::var_os("ProgramData") else {
        return Vec::new();
    };
    let file = PathBuf::from(data).join("Epic/UnrealEngineLauncher/LauncherInstalled.dat");
    let Some(json) = read(&file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return Vec::new();
    };
    json.get("InstallationList")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| {
            entry
                .get("AppName")
                .and_then(Value::as_str)
                .is_some_and(|name| name.starts_with("UE_"))
        })
        .filter_map(|entry| entry.get("InstallLocation")?.as_str().map(PathBuf::from))
        .collect()
}

/// Source builds registered with an id: the Windows registry key
/// `HKCU\Software\Epic Games\Unreal Engine\Builds`, or
/// `~/.config/Epic/UnrealEngine/Install.ini` on Linux and macOS.
fn registered_builds() -> Vec<(String, PathBuf)> {
    if cfg!(windows) {
        let spec = ProcessSpec::new("reg")
            .args(["query", r"HKCU\Software\Epic Games\Unreal Engine\Builds"]);
        let Ok(captured) = quenchlight_process::run_captured(
            &spec,
            &quenchlight_process::CancelToken::new(),
            Some(std::time::Duration::from_secs(5)),
        ) else {
            return Vec::new();
        };
        parse_reg_query(&captured.stdout)
    } else {
        let Some(home) = std::env::var_os("HOME") else {
            return Vec::new();
        };
        let file = PathBuf::from(home).join(".config/Epic/UnrealEngine/Install.ini");
        let text = read(&file).unwrap_or_default();
        crate::text::ConfigFile::parse(&text)
            .section("Installations")
            .map(|(id, path)| (id.to_owned(), PathBuf::from(path)))
            .collect()
    }
}

/// Values from `reg query` output: `    {GUID}    REG_SZ    D:/UE/Source`.
fn parse_reg_query(output: &str) -> Vec<(String, PathBuf)> {
    output
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.trim().split_once("REG_SZ")?;
            Some((name.trim().to_owned(), PathBuf::from(rest.trim())))
        })
        .collect()
}

fn program_files() -> Vec<PathBuf> {
    ["ProgramFiles", "ProgramW6432"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect()
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    #[test]
    fn reads_modules_plugins_and_targets() {
        let manifest = fixture("unreal").join("Fixture.uproject");
        let options = LoadOptions {
            // A folder that is not an engine: loading must still succeed.
            unreal_engine: Some(fixture("unreal")),
            ..LoadOptions::default()
        };
        let project = load(&manifest, &options).expect("load");
        assert_eq!(project.name, "Fixture");

        let modules: Vec<(&str, &str, Option<&str>)> = project
            .modules
            .iter()
            .map(|m| (m.name.as_str(), m.kind.as_str(), m.plugin.as_deref()))
            .collect();
        assert_eq!(
            modules,
            [
                ("Fixture", "Runtime", None),
                ("FixtureTools", "Editor", Some("FixtureTools")),
            ]
        );
        assert_eq!(
            project.modules[0].dependencies,
            [
                "Core",
                "CoreUObject",
                "Engine",
                "InputCore",
                "EnhancedInput",
                "FixtureTools"
            ]
        );

        let targets: Vec<(&str, &TargetKind)> = project
            .targets
            .iter()
            .map(|t| (t.name.as_str(), &t.kind))
            .collect();
        assert_eq!(
            targets,
            [
                ("FixtureEditor", &TargetKind::Editor),
                ("Fixture", &TargetKind::Game),
                ("FixtureServer", &TargetKind::Server),
            ]
        );
        assert!(project.excluded.contains(&PathBuf::from("Intermediate")));
        assert!(
            project
                .excluded
                .contains(&PathBuf::from("Plugins/FixtureTools/Binaries"))
        );
        // No engine, so no tasks, and a warning that says why.
        assert!(project.tasks.is_empty());
        assert!(
            project
                .warnings
                .iter()
                .any(|w| w.contains("not an Unreal Engine folder"))
        );
    }

    #[test]
    fn tasks_call_ubt_with_the_project() {
        let engine = UnrealEngine {
            root: PathBuf::from("/UE_5.8"),
            major: 5,
            minor: 8,
            patch: 4,
        };
        let manifest = Path::new("/p/Game.uproject");
        let targets = [Target {
            name: "GameEditor".into(),
            kind: TargetKind::Editor,
            module: None,
        }];
        let tasks = tasks(&engine, manifest, Path::new("/p"), &targets);
        let build = &tasks[0];
        assert_eq!(build.kind, TaskKind::Build);
        assert!(build.spec.program.ends_with(if cfg!(windows) {
            "Build.bat"
        } else {
            "Build.sh"
        }));
        let args: Vec<String> = build
            .spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "GameEditor");
        assert_eq!(args[1], host_platform());
        assert!(args.contains(&format!("-Project={}", manifest.display())));
        let generate = tasks
            .iter()
            .find(|t| t.kind == TaskKind::GenerateCompileCommands)
            .expect("generate task");
        assert!(
            generate
                .spec
                .args
                .iter()
                .any(|a| a == "-Mode=GenerateClangDatabase")
        );
    }

    #[test]
    fn rule_parsing() {
        assert_eq!(
            rule_dependencies(
                "PublicDependencyModuleNames.AddRange(new[] { \"Core\" /* \"Not\" */ });\nPrivateDependencyModuleNames.Add(\"Slate\");\nPublicIncludePaths.Add(\"Ignored\");"
            ),
            ["Core", "Slate"]
        );
        assert_eq!(target_type("Type = TargetType.Server;"), TargetKind::Server);
        assert_eq!(
            parse_reg_query(
                "\nHKEY_CURRENT_USER\\Software\\Epic Games\\Unreal Engine\\Builds\n    {ABC-1}    REG_SZ    D:/UE/Source\n"
            ),
            [("{ABC-1}".to_owned(), PathBuf::from("D:/UE/Source"))]
        );
        assert_eq!(parse_major_minor("5.7"), Some((5, 7)));
        assert_eq!(parse_major_minor("{5D3A-11}"), None);
    }
}
