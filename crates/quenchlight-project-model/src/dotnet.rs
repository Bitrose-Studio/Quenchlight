//! .NET solutions (`.sln`, `.slnx`) and projects (`.csproj`, `.fsproj`).
//!
//! The solution and project files are read directly: it is instant and needs
//! no SDK. MSBuild evaluation (conditions, imported props, multi-targeting
//! details) is left to the Roslyn language server and `dotnet build`, which
//! are the authority.

use std::path::{Path, PathBuf};

use quenchlight_process::ProcessSpec;

use crate::text::{xml_attribute_values, xml_element};
use crate::{
    LoadError, LoadOptions, Module, Project, ProjectKind, ProjectProvider, Target, TargetKind,
    Task, TaskKind, files_with_suffix, read, root_of, stem_without,
};

const PROJECT_SUFFIXES: [&str; 3] = [".csproj", ".fsproj", ".vbproj"];
/// The project-type GUID of a solution folder, which is not a project.
const SOLUTION_FOLDER: &str = "2150E333-8FDC-42A3-9474-1A3956D46DE8";

#[derive(Debug)]
pub struct DotNetProvider;

impl ProjectProvider for DotNetProvider {
    fn kind(&self) -> ProjectKind {
        ProjectKind::DotNet
    }

    fn detect(&self, dir: &Path) -> Option<PathBuf> {
        files_with_suffix(dir, ".slnx")
            .into_iter()
            .chain(files_with_suffix(dir, ".sln"))
            .next()
            .or_else(|| {
                PROJECT_SUFFIXES
                    .iter()
                    .find_map(|suffix| files_with_suffix(dir, suffix).into_iter().next())
            })
    }

    fn load(&self, manifest: &Path, _options: &LoadOptions) -> Result<Project, LoadError> {
        load(manifest)
    }
}

/// A project a solution lists.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SolutionEntry {
    name: String,
    path: PathBuf,
}

/// The projects in a classic `.sln`.
fn parse_sln(text: &str, root: &Path) -> Vec<SolutionEntry> {
    text.lines()
        .filter_map(|line| {
            // Project("{TYPE}") = "Name", "Path\To.csproj", "{GUID}"
            let rest = line.trim().strip_prefix("Project(\"")?;
            let (type_id, rest) = rest.split_once("\")")?;
            if type_id
                .trim_matches(['{', '}'])
                .eq_ignore_ascii_case(SOLUTION_FOLDER)
            {
                return None;
            }
            // Solution files have no escapes: a backslash is a path separator.
            let values: Vec<&str> = rest
                .split_once('=')?
                .1
                .split('"')
                .skip(1)
                .step_by(2)
                .collect();
            let name = (*values.first()?).to_owned();
            let path = values.get(1)?;
            Some(SolutionEntry {
                name,
                path: root.join(path.replace('\\', "/")),
            })
        })
        .filter(|entry| is_project_file(&entry.path))
        .collect()
}

/// The projects in an XML `.slnx`.
fn parse_slnx(text: &str, root: &Path) -> Vec<SolutionEntry> {
    xml_attribute_values(text, "Project", "Path")
        .into_iter()
        .map(|path| {
            let path = root.join(path.replace('\\', "/"));
            SolutionEntry {
                name: project_name(&path),
                path,
            }
        })
        .filter(|entry| is_project_file(&entry.path))
        .collect()
}

fn is_project_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    PROJECT_SUFFIXES.iter().any(|suffix| name.ends_with(suffix))
}

fn project_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned()
}

/// What a project file says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectInfo {
    kind: TargetKind,
    frameworks: Vec<String>,
    references: Vec<String>,
    sdk: Option<String>,
}

fn parse_project(text: &str) -> ProjectInfo {
    let output = xml_element(text, "OutputType").unwrap_or_default();
    let is_test = xml_element(text, "IsTestProject")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        || xml_attribute_values(text, "PackageReference", "Include")
            .iter()
            .any(|p| p.eq_ignore_ascii_case("Microsoft.NET.Test.Sdk"));
    let kind = if is_test {
        TargetKind::Test
    } else if output.eq_ignore_ascii_case("Exe") || output.eq_ignore_ascii_case("WinExe") {
        TargetKind::Executable
    } else {
        TargetKind::Library
    };
    let frameworks = xml_element(text, "TargetFrameworks")
        .or_else(|| xml_element(text, "TargetFramework"))
        .map(|v| {
            v.split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let references = xml_attribute_values(text, "ProjectReference", "Include")
        .iter()
        .map(|path| {
            let path = path.replace('\\', "/");
            project_name(Path::new(&path))
        })
        .collect();
    let sdk = xml_attribute_values(text, "Project", "Sdk")
        .into_iter()
        .next();
    ProjectInfo {
        kind,
        frameworks,
        references,
        sdk,
    }
}

fn load(manifest: &Path) -> Result<Project, LoadError> {
    let root = root_of(manifest);
    let lower = manifest.to_string_lossy().to_ascii_lowercase();
    let mut warnings = Vec::new();
    let (name, entries) = if lower.ends_with(".slnx") {
        (
            stem_without(manifest, ".slnx"),
            parse_slnx(&read(manifest)?, &root),
        )
    } else if lower.ends_with(".sln") {
        (
            stem_without(manifest, ".sln"),
            parse_sln(&read(manifest)?, &root),
        )
    } else {
        let name = project_name(manifest);
        (
            name.clone(),
            vec![SolutionEntry {
                name,
                path: manifest.to_path_buf(),
            }],
        )
    };

    let mut modules = Vec::new();
    let mut targets = Vec::new();
    let mut tasks = vec![Task {
        label: format!("Build {name}"),
        kind: TaskKind::Build,
        target: None,
        spec: ProcessSpec::new("dotnet")
            .arg("build")
            .arg(manifest.as_os_str())
            .cwd(&root),
    }];
    let mut excluded = Vec::new();
    let mut has_tests = false;
    for entry in &entries {
        let info = match read(&entry.path) {
            Ok(text) => parse_project(&text),
            Err(error) => {
                warnings.push(format!(
                    "{}: could not read {}: {error}",
                    entry.name,
                    entry.path.display()
                ));
                continue;
            }
        };
        let folder = root_of(&entry.path);
        if let Ok(relative) = folder.strip_prefix(&root) {
            excluded.push(relative.join("bin"));
            excluded.push(relative.join("obj"));
        }
        let mut kind = match info.kind {
            TargetKind::Executable => "Exe".to_owned(),
            TargetKind::Test => "Test".to_owned(),
            _ => "Library".to_owned(),
        };
        if !info.frameworks.is_empty() {
            kind = format!("{kind} ({})", info.frameworks.join(", "));
        }
        if info.sdk.as_deref().is_some_and(|s| s.starts_with("Godot")) {
            kind = format!("{kind}, Godot");
        }
        modules.push(Module {
            name: entry.name.clone(),
            kind,
            path: folder,
            dependencies: info.references.clone(),
            plugin: None,
        });
        if info.kind == TargetKind::Executable {
            tasks.push(Task {
                label: format!("Run {}", entry.name),
                kind: TaskKind::Run,
                target: Some(entry.name.clone()),
                spec: ProcessSpec::new("dotnet")
                    .args(["run", "--project"])
                    .arg(entry.path.as_os_str())
                    .cwd(&root),
            });
        }
        has_tests |= info.kind == TargetKind::Test;
        targets.push(Target {
            name: entry.name.clone(),
            kind: info.kind,
            module: Some(entry.name.clone()),
        });
    }
    if has_tests {
        tasks.push(Task {
            label: format!("Test {name}"),
            kind: TaskKind::Test,
            target: None,
            spec: ProcessSpec::new("dotnet")
                .arg("test")
                .arg(manifest.as_os_str())
                .cwd(&root),
        });
    }
    tasks.push(Task {
        label: format!("Clean {name}"),
        kind: TaskKind::Clean,
        target: None,
        spec: ProcessSpec::new("dotnet")
            .arg("clean")
            .arg(manifest.as_os_str())
            .cwd(&root),
    });
    if entries.is_empty() {
        warnings.push("the solution lists no projects".to_owned());
    }
    excluded.sort();
    excluded.dedup();

    Ok(Project {
        kind: ProjectKind::DotNet,
        name,
        root,
        manifest: manifest.to_path_buf(),
        modules,
        targets,
        tasks,
        excluded,
        compile_commands_dir: None,
        toolchain: None,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    #[test]
    fn reads_the_fixture_solution() {
        let project = load(&fixture("dotnet").join("Fixture.sln")).expect("load");
        assert_eq!(project.name, "Fixture");
        let modules: Vec<(&str, &str, &[String])> = project
            .modules
            .iter()
            .map(|m| (m.name.as_str(), m.kind.as_str(), m.dependencies.as_slice()))
            .collect();
        assert_eq!(
            modules,
            [
                ("App", "Exe (net9.0)", &["Lib".to_owned()][..]),
                ("Lib", "Library (net9.0)", &[][..]),
            ]
        );
        let labels: Vec<&str> = project.tasks.iter().map(|t| t.label.as_str()).collect();
        assert_eq!(labels, ["Build Fixture", "Run App", "Clean Fixture"]);
        assert!(project.excluded.contains(&PathBuf::from("App/obj")));
        assert!(project.warnings.is_empty(), "{:?}", project.warnings);
    }

    #[test]
    fn slnx_and_solution_folders() {
        let root = Path::new("/r");
        let slnx = r#"<Solution>
  <Folder Name="/src/">
    <Project Path="src/App/App.csproj" />
    <Project Path="src\Lib\Lib.fsproj" Type="Classic F#" />
  </Folder>
  <Project Path="tools/setup.vcxproj" />
</Solution>"#;
        let entries = parse_slnx(slnx, root);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["App", "Lib"]);
        assert_eq!(entries[1].path, root.join("src/Lib/Lib.fsproj"));

        let sln = "Project(\"{2150E333-8FDC-42A3-9474-1A3956D46DE8}\") = \"src\", \"src\", \"{1}\"\nEndProject\nProject(\"{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}\") = \"App\", \"src\\App\\App.csproj\", \"{2}\"\nEndProject\n";
        let entries = parse_sln(sln, root);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, root.join("src/App/App.csproj"));
    }

    #[test]
    fn project_kinds() {
        let test = parse_project(
            r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFrameworks>net8.0;net9.0</TargetFrameworks></PropertyGroup>
<ItemGroup><PackageReference Include="Microsoft.NET.Test.Sdk" Version="17.0.0" /></ItemGroup></Project>"#,
        );
        assert_eq!(test.kind, TargetKind::Test);
        assert_eq!(test.frameworks, ["net8.0", "net9.0"]);
        let godot = parse_project(r#"<Project Sdk="Godot.NET.Sdk/4.7.2"></Project>"#);
        assert_eq!(godot.kind, TargetKind::Library);
        assert_eq!(godot.sdk.as_deref(), Some("Godot.NET.Sdk/4.7.2"));
    }
}
