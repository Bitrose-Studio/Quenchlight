//! Cargo packages and workspaces, read with `cargo metadata`.
//!
//! `--no-deps` keeps it to the workspace's own packages: it needs no network
//! and no dependency resolution, so it answers in well under a second.

use std::path::{Path, PathBuf};

use quenchlight_process::{Outcome, ProcessSpec, run_captured};
use serde_json::Value;

use crate::{
    LoadError, LoadOptions, Module, Project, ProjectKind, ProjectProvider, Target, TargetKind,
    Task, TaskKind, Toolchain, root_of,
};

#[derive(Debug)]
pub struct CargoProvider;

impl ProjectProvider for CargoProvider {
    fn kind(&self) -> ProjectKind {
        ProjectKind::Cargo
    }

    fn detect(&self, dir: &Path) -> Option<PathBuf> {
        let manifest = dir.join("Cargo.toml");
        manifest.is_file().then_some(manifest)
    }

    fn load(&self, manifest: &Path, options: &LoadOptions) -> Result<Project, LoadError> {
        let root = root_of(manifest);
        let spec = ProcessSpec::new("cargo")
            .args([
                "metadata",
                "--format-version",
                "1",
                "--no-deps",
                "--manifest-path",
            ])
            .arg(manifest.as_os_str())
            .cwd(&root);
        let captured =
            run_captured(&spec, &options.cancel, Some(options.tool_timeout)).map_err(|error| {
                LoadError::Tool {
                    tool: "cargo".to_owned(),
                    message: error.to_string(),
                }
            })?;
        match captured.outcome {
            Outcome::Cancelled => return Err(LoadError::Cancelled),
            Outcome::TimedOut => {
                return Err(LoadError::Tool {
                    tool: "cargo metadata".to_owned(),
                    message: "timed out".to_owned(),
                });
            }
            Outcome::Exited { success: false, .. } => {
                return Err(LoadError::Tool {
                    tool: "cargo metadata".to_owned(),
                    message: captured.stderr.trim().to_owned(),
                });
            }
            Outcome::Exited { success: true, .. } => {}
        }
        let metadata: Value =
            serde_json::from_str(&captured.stdout).map_err(|error| LoadError::Parse {
                path: manifest.to_path_buf(),
                message: format!("cargo metadata output: {error}"),
            })?;
        let mut project = from_metadata(&metadata, manifest)?;
        project.toolchain = cargo_version(options).map(|version| Toolchain {
            name: "Cargo".to_owned(),
            version: Some(version),
            path: PathBuf::from("cargo"),
        });
        Ok(project)
    }
}

fn cargo_version(options: &LoadOptions) -> Option<String> {
    let captured = run_captured(
        &ProcessSpec::new("cargo").arg("--version"),
        &options.cancel,
        Some(options.tool_timeout),
    )
    .ok()?;
    captured
        .outcome
        .success()
        .then(|| captured.stdout.split_whitespace().nth(1).map(str::to_owned))
        .flatten()
}

fn from_metadata(metadata: &Value, manifest: &Path) -> Result<Project, LoadError> {
    let root = root_of(manifest);
    let packages = metadata
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| LoadError::Parse {
            path: manifest.to_path_buf(),
            message: "cargo metadata has no packages".to_owned(),
        })?;

    let mut modules = Vec::new();
    let mut targets = Vec::new();
    let mut tasks = vec![Task {
        label: "cargo build".to_owned(),
        kind: TaskKind::Build,
        target: None,
        spec: ProcessSpec::new("cargo")
            .args(["build", "--workspace"])
            .cwd(&root),
    }];
    let mut root_package = None;
    for package in packages {
        let Some(name) = package.get("name").and_then(Value::as_str) else {
            continue;
        };
        let package_manifest = package
            .get("manifest_path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_default();
        if same_file(&package_manifest, manifest) {
            root_package = Some(name.to_owned());
        }
        let dependencies = package
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|d| d.get("kind").is_none_or(Value::is_null))
            .filter_map(|d| d.get("name")?.as_str().map(str::to_owned))
            .collect();
        modules.push(Module {
            name: name.to_owned(),
            kind: "package".to_owned(),
            path: root_of(&package_manifest),
            dependencies,
            plugin: None,
        });
        for target in package
            .get("targets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(target_name) = target.get("name").and_then(Value::as_str) else {
                continue;
            };
            let kinds: Vec<&str> = target
                .get("kind")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let kind = target_kind(&kinds);
            if kind == TargetKind::Executable {
                tasks.push(Task {
                    label: format!("cargo run --bin {target_name}"),
                    kind: TaskKind::Run,
                    target: Some(target_name.to_owned()),
                    spec: ProcessSpec::new("cargo")
                        .args(["run", "--package", name, "--bin", target_name])
                        .cwd(&root),
                });
            }
            targets.push(Target {
                name: target_name.to_owned(),
                kind,
                module: Some(name.to_owned()),
            });
        }
    }
    tasks.push(Task {
        label: "cargo test".to_owned(),
        kind: TaskKind::Test,
        target: None,
        spec: ProcessSpec::new("cargo")
            .args(["test", "--workspace"])
            .cwd(&root),
    });
    tasks.push(Task {
        label: "cargo clean".to_owned(),
        kind: TaskKind::Clean,
        target: None,
        spec: ProcessSpec::new("cargo").arg("clean").cwd(&root),
    });

    let excluded = metadata
        .get("target_directory")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .and_then(|dir| relative_to(&dir, &root))
        .into_iter()
        .collect();
    let name = root_package.unwrap_or_else(|| {
        root.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_owned()
    });

    Ok(Project {
        kind: ProjectKind::Cargo,
        name,
        root,
        manifest: manifest.to_path_buf(),
        modules,
        targets,
        tasks,
        excluded,
        compile_commands_dir: None,
        toolchain: None,
        warnings: Vec::new(),
    })
}

fn target_kind(kinds: &[&str]) -> TargetKind {
    let has = |k: &str| kinds.contains(&k);
    if has("bin") {
        TargetKind::Executable
    } else if has("test") {
        TargetKind::Test
    } else if has("example") {
        TargetKind::Example
    } else if has("bench") {
        TargetKind::Benchmark
    } else if has("custom-build") {
        TargetKind::BuildScript
    } else if kinds.iter().any(|k| {
        matches!(
            *k,
            "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro"
        )
    }) {
        TargetKind::Library
    } else {
        TargetKind::Other(kinds.join(","))
    }
}

/// `path` relative to `root`, comparing canonical paths so `\\?\` prefixes
/// and case on Windows do not matter.
fn relative_to(path: &Path, root: &Path) -> Option<PathBuf> {
    let path = canonical(path);
    let root = canonical(root);
    path.strip_prefix(&root).ok().map(Path::to_path_buf)
}

/// The canonical form of `path`, which may not exist yet (a `target` folder
/// before the first build): canonicalise the nearest existing ancestor.
fn canonical(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        if let Ok(base) = current.canonicalize() {
            return missing.iter().rev().fold(base, |acc, part| acc.join(part));
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_owned());
                current = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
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
    fn reads_the_fixture_workspace() {
        let manifest = fixture("cargo").join("Cargo.toml");
        let project = CargoProvider
            .load(&manifest, &LoadOptions::default())
            .expect("load");
        assert_eq!(project.name, "cargo");
        let mut modules: Vec<(&str, Vec<String>)> = project
            .modules
            .iter()
            .map(|m| (m.name.as_str(), m.dependencies.clone()))
            .collect();
        modules.sort();
        assert_eq!(
            modules,
            [
                ("fixture-app", vec!["fixture-core".to_owned()]),
                ("fixture-core", vec![]),
            ]
        );
        let mut targets: Vec<(&str, &TargetKind)> = project
            .targets
            .iter()
            .map(|t| (t.name.as_str(), &t.kind))
            .collect();
        targets.sort_by_key(|t| t.0);
        assert_eq!(
            targets,
            [
                ("fixture-app", &TargetKind::Executable),
                ("fixture_core", &TargetKind::Library),
            ]
        );
        assert!(
            project
                .tasks
                .iter()
                .any(|t| t.label == "cargo run --bin fixture-app")
        );
        assert_eq!(project.excluded, [PathBuf::from("target")]);
        assert!(project.toolchain.is_some());
    }

    #[test]
    fn target_kinds() {
        assert_eq!(target_kind(&["proc-macro"]), TargetKind::Library);
        assert_eq!(target_kind(&["custom-build"]), TargetKind::BuildScript);
        assert_eq!(target_kind(&["bin"]), TargetKind::Executable);
    }
}
