//! CMake projects, read through the CMake File API.
//!
//! The File API is CMake's supported way for IDEs to learn a project's
//! targets: write a query file into the build folder, configure, and read the
//! JSON replies. Configuring runs the project's CMake code, so loading takes
//! as long as a configure (seconds, longer the first time).

use std::path::{Path, PathBuf};

use quenchlight_process::{Outcome, ProcessSpec, run_captured};
use serde_json::Value;

use crate::{
    LoadError, LoadOptions, Module, Project, ProjectKind, ProjectProvider, Target, TargetKind,
    Task, TaskKind, Toolchain, read, root_of,
};

const CLIENT: &str = "client-quenchlight";

#[derive(Debug)]
pub struct CMakeProvider;

impl ProjectProvider for CMakeProvider {
    fn kind(&self) -> ProjectKind {
        ProjectKind::CMake
    }

    fn detect(&self, dir: &Path) -> Option<PathBuf> {
        let manifest = dir.join("CMakeLists.txt");
        manifest.is_file().then_some(manifest)
    }

    fn load(&self, manifest: &Path, options: &LoadOptions) -> Result<Project, LoadError> {
        let root = root_of(manifest);
        let build = options
            .cmake_build_dir
            .clone()
            .unwrap_or_else(|| root.join("build"));
        let query = build.join(".cmake/api/v1/query").join(CLIENT);
        std::fs::create_dir_all(&query)
            .and_then(|()| std::fs::write(query.join("codemodel-v2"), ""))
            .map_err(|error| LoadError::Io {
                path: query.clone(),
                message: error.to_string(),
            })?;

        let configure = configure_spec(&root, &build);
        let captured = run_captured(&configure, &options.cancel, Some(options.tool_timeout))
            .map_err(|error| LoadError::Tool {
                tool: "cmake".to_owned(),
                message: error.to_string(),
            })?;
        match captured.outcome {
            Outcome::Cancelled => return Err(LoadError::Cancelled),
            Outcome::TimedOut => {
                return Err(LoadError::Tool {
                    tool: "cmake".to_owned(),
                    message: "configure timed out".to_owned(),
                });
            }
            Outcome::Exited { success: false, .. } => {
                let output = format!("{}\n{}", captured.stdout, captured.stderr);
                return Err(LoadError::Tool {
                    tool: "cmake".to_owned(),
                    message: format!("configure failed:\n{}", tail(&output, 20)),
                });
            }
            Outcome::Exited { success: true, .. } => {}
        }

        let mut project = from_reply(manifest, &build)?;
        project.tasks.insert(
            0,
            Task {
                label: "Configure".to_owned(),
                kind: TaskKind::Configure,
                target: None,
                spec: configure,
            },
        );
        Ok(project)
    }
}

fn configure_spec(root: &Path, build: &Path) -> ProcessSpec {
    ProcessSpec::new("cmake")
        .arg("-S")
        .arg(root.as_os_str())
        .arg("-B")
        .arg(build.as_os_str())
        // Written only by the Makefile and Ninja generators.
        .arg("-DCMAKE_EXPORT_COMPILE_COMMANDS=ON")
        .cwd(root)
}

/// Build the project from the File API replies in `build`.
fn from_reply(manifest: &Path, build: &Path) -> Result<Project, LoadError> {
    let root = root_of(manifest);
    let reply_dir = build.join(".cmake/api/v1/reply");
    let index = latest_index(&reply_dir).ok_or_else(|| LoadError::Tool {
        tool: "cmake".to_owned(),
        message: format!("no File API reply in {}", reply_dir.display()),
    })?;
    let index = read_json(&index)?;
    let codemodel_file = index
        .get("objects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|o| o.get("kind").and_then(Value::as_str) == Some("codemodel"))
        .and_then(|o| o.get("jsonFile")?.as_str())
        .ok_or_else(|| LoadError::Tool {
            tool: "cmake".to_owned(),
            message: "the File API reply has no codemodel".to_owned(),
        })?;
    let codemodel = read_json(&reply_dir.join(codemodel_file))?;
    let generator = index
        .pointer("/cmake/generator/name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let multi_config = index
        .pointer("/cmake/generator/multiConfig")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cmake_version = index
        .pointer("/cmake/version/string")
        .and_then(Value::as_str)
        .map(str::to_owned);

    let configuration = codemodel
        .get("configurations")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .ok_or_else(|| LoadError::Tool {
            tool: "cmake".to_owned(),
            message: "the codemodel has no configuration".to_owned(),
        })?;
    let config_name = configuration
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let source_root = codemodel
        .pointer("/paths/source")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| root.clone());
    let directories: Vec<PathBuf> = configuration
        .get("directories")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|d| source_root.join(d.get("source").and_then(Value::as_str).unwrap_or(".")))
        .collect();
    let projects: Vec<&Value> = configuration
        .get("projects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let project_name = |index: Option<u64>| {
        index
            .and_then(|i| projects.get(i as usize))
            .and_then(|p| p.get("name")?.as_str())
            .map(str::to_owned)
    };

    let mut targets = Vec::new();
    let mut tasks = Vec::new();
    let mut build_args: Vec<String> = vec!["--build".into(), build.display().to_string()];
    if multi_config && !config_name.is_empty() {
        build_args.push("--config".into());
        build_args.push(config_name.clone());
    }
    tasks.push(Task {
        label: if config_name.is_empty() {
            "Build all".to_owned()
        } else {
            format!("Build all ({config_name})")
        },
        kind: TaskKind::Build,
        target: None,
        spec: ProcessSpec::new("cmake").args(&build_args).cwd(&root),
    });
    for entry in configuration
        .get("targets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(file)) = (
            entry.get("name").and_then(Value::as_str),
            entry.get("jsonFile").and_then(Value::as_str),
        ) else {
            continue;
        };
        let detail = read_json(&reply_dir.join(file))?;
        let kind = match detail.get("type").and_then(Value::as_str).unwrap_or("") {
            "EXECUTABLE" => TargetKind::Executable,
            "STATIC_LIBRARY" | "SHARED_LIBRARY" | "MODULE_LIBRARY" | "OBJECT_LIBRARY"
            | "INTERFACE_LIBRARY" => TargetKind::Library,
            // ALL_BUILD and ZERO_CHECK are generator plumbing.
            "UTILITY" if matches!(name, "ALL_BUILD" | "ZERO_CHECK") => continue,
            other => TargetKind::Other(other.to_ascii_lowercase()),
        };
        let module = project_name(entry.get("projectIndex").and_then(Value::as_u64));
        let mut args = build_args.clone();
        args.extend(["--target".to_owned(), name.to_owned()]);
        tasks.push(Task {
            label: format!("Build {name}"),
            kind: TaskKind::Build,
            target: Some(name.to_owned()),
            spec: ProcessSpec::new("cmake").args(&args).cwd(&root),
        });
        if kind == TargetKind::Executable
            && let Some(artifact) = detail.pointer("/artifacts/0/path").and_then(Value::as_str)
        {
            let artifact = build.join(artifact);
            tasks.push(Task {
                label: format!("Run {name}"),
                kind: TaskKind::Run,
                target: Some(name.to_owned()),
                spec: ProcessSpec::new(&artifact).cwd(&root),
            });
        }
        targets.push(Target {
            name: name.to_owned(),
            kind,
            module,
        });
    }

    let modules = projects
        .iter()
        .filter_map(|p| {
            let name = p.get("name")?.as_str()?.to_owned();
            let directory = p
                .pointer("/directoryIndexes/0")
                .and_then(Value::as_u64)
                .and_then(|i| directories.get(i as usize).cloned())
                .unwrap_or_else(|| root.clone());
            Some(Module {
                name,
                kind: "project".to_owned(),
                path: directory,
                dependencies: Vec::new(),
                plugin: None,
            })
        })
        .collect();
    let mut clean_args = build_args.clone();
    clean_args.extend(["--target".to_owned(), "clean".to_owned()]);
    tasks.push(Task {
        label: "Clean".to_owned(),
        kind: TaskKind::Clean,
        target: None,
        spec: ProcessSpec::new("cmake").args(&clean_args).cwd(&root),
    });

    let mut warnings = Vec::new();
    let compile_commands = build.join("compile_commands.json");
    let compile_commands_dir = if compile_commands.is_file() {
        Some(build.to_path_buf())
    } else {
        warnings.push(format!(
            "the {generator} generator writes no compile_commands.json, so clangd gets no flags; configure with Ninja or Makefiles"
        ));
        None
    };
    let name = project_name(Some(0)).unwrap_or_else(|| {
        root.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("CMake project")
            .to_owned()
    });
    let excluded = build
        .strip_prefix(&root)
        .ok()
        .map(Path::to_path_buf)
        .into_iter()
        .collect();

    Ok(Project {
        kind: ProjectKind::CMake,
        name,
        root,
        manifest: manifest.to_path_buf(),
        modules,
        targets,
        tasks,
        excluded,
        compile_commands_dir,
        toolchain: Some(Toolchain {
            name: format!("CMake ({generator})"),
            version: cmake_version,
            path: PathBuf::from("cmake"),
        }),
        warnings,
    })
}

/// The newest `index-*.json`: names sort by time.
fn latest_index(reply_dir: &Path) -> Option<PathBuf> {
    let mut indexes: Vec<PathBuf> = std::fs::read_dir(reply_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("index-") && n.ends_with(".json"))
        })
        .collect();
    indexes.sort();
    indexes.pop()
}

fn read_json(path: &Path) -> Result<Value, LoadError> {
    serde_json::from_str(&read(path)?).map_err(|error| LoadError::Parse {
        path: path.to_path_buf(),
        message: error.to_string(),
    })
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{find_on_path, fixture};

    #[test]
    fn configures_the_fixture() {
        if find_on_path("cmake").is_none() {
            eprintln!("cmake not on PATH; skipped");
            return;
        }
        let build = crate::tests::tempdir("cmake-build");
        let options = LoadOptions {
            cmake_build_dir: Some(build.clone()),
            ..LoadOptions::default()
        };
        let manifest = fixture("cmake").join("CMakeLists.txt");
        let project = CMakeProvider.load(&manifest, &options).expect("load");
        assert_eq!(project.name, "Fixture");
        let mut targets: Vec<(&str, &TargetKind)> = project
            .targets
            .iter()
            .map(|t| (t.name.as_str(), &t.kind))
            .collect();
        targets.sort_by_key(|t| t.0);
        assert_eq!(
            targets,
            [
                ("fixture_app", &TargetKind::Executable),
                ("greeter", &TargetKind::Library),
                ("greeter_test", &TargetKind::Executable),
            ]
        );
        assert!(
            project
                .targets
                .iter()
                .all(|t| t.module.as_deref() == Some("Fixture"))
        );
        assert_eq!(project.modules.len(), 1);
        assert!(project.tasks.iter().any(|t| t.label == "Run fixture_app"));
        assert_eq!(project.tasks[0].kind, TaskKind::Configure);
        let _ = std::fs::remove_dir_all(build);
    }
}
