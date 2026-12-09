//! Detect, load and build real projects with their own toolchains.
//!
//! ```sh
//! cargo run -p quenchlight-build --example project_probe -- [options] <folder>...
//! ```
//!
//! With no folder, probes the fixtures in `tests/fixtures/project`.
//!
//! Options:
//! - `--build`: run each project's default build task (Godot: import, then
//!   run the project headless; it quits by itself).
//! - `--compile-commands`: for Unreal, run UBT's clang-database mode.
//! - `--unreal-engine <folder>`: build Unreal projects with this engine.
//! - `--godot <exe>`: use this Godot editor.
//! - `--task <label>`: run the task with this label instead of the default build.

use std::path::{Path, PathBuf};
use std::time::Instant;

use quenchlight_build::{TaskEvent, TaskRun};
use quenchlight_project_model::{LoadOptions, Project, ProjectKind, Task, TaskKind, detect, load};

#[derive(Default)]
struct Args {
    folders: Vec<PathBuf>,
    build: bool,
    compile_commands: bool,
    task: Option<String>,
    options: LoadOptions,
}

fn parse_args() -> Args {
    let mut args = Args::default();
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--build" => args.build = true,
            "--compile-commands" => args.compile_commands = true,
            "--unreal-engine" => args.options.unreal_engine = iter.next().map(PathBuf::from),
            "--godot" => args.options.godot = iter.next().map(PathBuf::from),
            "--task" => args.task = iter.next(),
            _ => args.folders.push(PathBuf::from(arg)),
        }
    }
    if args.folders.is_empty() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/project");
        for name in ["cmake", "cargo", "dotnet", "unreal", "godot"] {
            args.folders.push(fixtures.join(name));
        }
    }
    args
}

fn main() {
    let args = parse_args();
    let mut failures = 0;
    for folder in &args.folders {
        let folder = folder.canonicalize().unwrap_or_else(|_| folder.clone());
        println!("\n=== {}", folder.display());
        let found = detect(&folder);
        if found.is_empty() {
            println!("  no project found");
            failures += 1;
            continue;
        }
        for detected in found {
            let started = Instant::now();
            let project = match load(&detected, &args.options) {
                Ok(project) => project,
                Err(error) => {
                    println!("  {} load failed: {error}", detected.kind);
                    failures += 1;
                    continue;
                }
            };
            print_project(&project, started.elapsed().as_millis());
            let mut tasks: Vec<Task> = Vec::new();
            if let Some(label) = &args.task {
                match project.tasks.iter().find(|t| &t.label == label) {
                    Some(task) => tasks.push(task.clone()),
                    None => {
                        println!("  no task labelled {label:?}");
                        failures += 1;
                    }
                }
            }
            if args.compile_commands
                && let Some(task) = project.tasks_of(TaskKind::GenerateCompileCommands).next()
            {
                tasks.push(task.clone());
            }
            if args.build {
                tasks.extend(project.default_build().cloned());
                if project.kind == ProjectKind::Godot
                    && let Some(run) = project.tasks_of(TaskKind::Run).next()
                {
                    let mut run = run.clone();
                    run.label = format!("{} (headless)", run.label);
                    run.spec.args.insert(0, "--headless".into());
                    tasks.push(run);
                }
            }
            for task in tasks {
                if !run_task(&task) {
                    failures += 1;
                }
            }
        }
    }
    println!();
    if failures > 0 {
        println!("{failures} failure(s)");
        std::process::exit(1);
    }
    println!("all ok");
}

fn print_project(project: &Project, load_ms: u128) {
    println!(
        "  {} project {:?}, loaded in {load_ms} ms",
        project.kind, project.name
    );
    if let Some(toolchain) = &project.toolchain {
        println!(
            "  toolchain: {} {} ({})",
            toolchain.name,
            toolchain.version.as_deref().unwrap_or(""),
            toolchain.path.display()
        );
    }
    println!("  modules:");
    for module in &project.modules {
        let plugin = module
            .plugin
            .as_ref()
            .map(|p| format!(" [plugin {p}]"))
            .unwrap_or_default();
        let deps = if module.dependencies.is_empty() {
            String::new()
        } else {
            format!(" -> {}", module.dependencies.join(", "))
        };
        println!("    {} ({}){plugin}{deps}", module.name, module.kind);
    }
    println!("  targets:");
    for target in &project.targets {
        println!("    {} ({})", target.name, target.kind);
    }
    println!("  tasks:");
    for task in &project.tasks {
        println!("    [{:?}] {}", task.kind, task.label);
    }
    if !project.excluded.is_empty() {
        let excluded: Vec<String> = project
            .excluded
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        println!("  excluded: {}", excluded.join(", "));
    }
    if let Some(dir) = &project.compile_commands_dir {
        println!("  compile_commands.json in {}", dir.display());
    }
    for warning in &project.warnings {
        println!("  warning: {warning}");
    }
}

fn run_task(task: &Task) -> bool {
    println!("  --- {}: {}", task.label, task.spec);
    let mut tail: Vec<String> = Vec::new();
    let result = TaskRun::start(task).wait(|event| {
        if let TaskEvent::Output { line, .. } = event {
            tail.push(line.clone());
            if tail.len() > 8 {
                tail.remove(0);
            }
        }
    });
    for line in &tail {
        println!("      | {line}");
    }
    for problem in result.problems.iter().take(10) {
        println!(
            "      problem: {}:{}:{} {:?} {}",
            problem.path,
            problem.line.unwrap_or(0),
            problem.column.unwrap_or(0),
            problem.severity,
            problem.message
        );
    }
    match (&result.outcome, &result.error) {
        (_, Some(error)) => println!("  !!! could not run: {error}"),
        (Some(outcome), None) => println!(
            "  {} {:?} in {:.1} s",
            if result.success() { "ok" } else { "!!!" },
            outcome,
            result.duration.as_secs_f64()
        ),
        (None, None) => println!("  !!! no result"),
    }
    result.success()
}
