//! Runs one scenario against each language server and prints timings.
//!
//! ```text
//! cargo run --release -p quenchlight-lsp --example lsp_probe [clangd|roslyn|rust-analyzer|godot ...]
//! ```
//!
//! For each server, on the fixture project in `tests/fixtures/lsp`: start,
//! wait for the deliberate error, go to a definition in another file, complete
//! members, cancel a request, kill the server and wait for it to come back with
//! the document re-sent, then fix the error and wait for clean diagnostics.
//! Set `RUST_LOG=quenchlight=debug` to see the servers' logs.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use quenchlight_lsp::{
    RequestError, ServerKind, Session, SessionConfig, SessionEvent, SessionState, Severity,
};

const STEP_TIMEOUT: Duration = Duration::from_secs(180);

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "quenchlight=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let wanted: Vec<String> = std::env::args().skip(1).collect();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/lsp");
    let fixtures = std::path::absolute(&fixtures).unwrap_or(fixtures);

    let mut failed = false;
    let mut rows = Vec::new();
    for kind in ServerKind::ALL {
        if !wanted.is_empty() && !wanted.iter().any(|w| w == kind.name()) {
            continue;
        }
        println!("== {kind}");
        match probe(kind, &fixtures) {
            Ok(row) => rows.push(row),
            Err(error) => {
                println!("   FAILED: {error}");
                failed = true;
            }
        }
    }

    println!();
    println!(
        "| Server | Version | Ready | First diagnostics | Definition | Completion (items) | Cancel | Crash to diagnostics | Fix to clean | Memory |"
    );
    println!("|---|---|---:|---:|---:|---:|---|---:|---:|---:|");
    for row in rows {
        println!("{row}");
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn ms(duration: Duration) -> String {
    format!("{:.0} ms", duration.as_secs_f64() * 1000.0)
}

/// Poll until `done` returns true, collecting events.
fn wait_until(
    session: &mut Session,
    what: &str,
    mut done: impl FnMut(&Session, &[SessionEvent]) -> bool,
) -> Result<Duration, String> {
    let start = Instant::now();
    loop {
        let events = session.poll();
        for event in &events {
            match event {
                SessionEvent::Progress {
                    title,
                    message,
                    done,
                } if *done || message.is_none() => {
                    println!("   progress: {title} {}", if *done { "done" } else { "" });
                }
                SessionEvent::Crashed {
                    health, decision, ..
                } => {
                    println!("   crashed: {health:?} -> {decision:?}");
                }
                SessionEvent::Restarted { attempt } => println!("   restarted (attempt {attempt})"),
                SessionEvent::ProjectsLoaded => println!("   projects loaded"),
                SessionEvent::Message { text } => println!("   server says: {text}"),
                _ => {}
            }
        }
        if done(session, &events) {
            return Ok(start.elapsed());
        }
        if let SessionState::Failed { reason } = session.state() {
            return Err(format!("{what}: session failed: {reason}"));
        }
        if start.elapsed() > STEP_TIMEOUT {
            let log = session
                .logs()
                .last()
                .map(|l| l.tail(15))
                .unwrap_or_default();
            return Err(format!("{what}: timed out\n--- server log ---\n{log}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn errors(session: &Session, path: &Path) -> usize {
    session
        .diagnostics(path)
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count()
}

fn find(text: &str, needle: &str) -> Result<usize, String> {
    text.find(needle)
        .ok_or_else(|| format!("fixture text has no {needle:?}"))
}

/// Writes a file's original text back when dropped.
struct Restore {
    path: PathBuf,
    text: String,
}

impl Drop for Restore {
    fn drop(&mut self) {
        if let Err(error) = std::fs::write(&self.path, &self.text) {
            eprintln!("could not restore {}: {error}", self.path.display());
        }
    }
}

struct Fixture {
    root: PathBuf,
    main: PathBuf,
    /// The file go-to-definition should reach.
    definition_file: &'static str,
    greet: &'static str,
    member_access: &'static str,
    /// Indentation for a new line in a function body.
    indent: &'static str,
}

fn fixture(kind: ServerKind, fixtures: &Path) -> Fixture {
    match kind {
        ServerKind::Clangd => Fixture {
            root: fixtures.join("cpp"),
            main: fixtures.join("cpp").join("main.cpp"),
            definition_file: "greeter.h",
            greet: "greet(2)",
            member_access: "greeter.",
            indent: "    ",
        },
        ServerKind::Roslyn => Fixture {
            root: fixtures.join("csharp"),
            main: fixtures.join("csharp").join("Program.cs"),
            definition_file: "Greeter.cs",
            greet: "Greet(2)",
            member_access: "greeter.",
            indent: "    ",
        },
        ServerKind::RustAnalyzer => Fixture {
            root: fixtures.join("rust"),
            main: fixtures.join("rust").join("src").join("main.rs"),
            definition_file: "greeter.rs",
            greet: "greet(2)",
            member_access: "greeter.",
            indent: "    ",
        },
        // The Godot project fixture; scripts/probe.gd is not used by any
        // scene, so the deliberate error does not stop the project running.
        ServerKind::Godot => {
            let root = fixtures.join("..").join("project").join("godot");
            Fixture {
                main: root.join("scripts").join("probe.gd"),
                root,
                definition_file: "greeter.gd",
                greet: "greet(\"probe\")",
                member_access: "greeter.",
                indent: "\t",
            }
        }
    }
}

fn probe(kind: ServerKind, fixtures: &Path) -> Result<String, String> {
    let fx = fixture(kind, fixtures);
    let program = kind.locate_for(&fx.root).map_err(|e| e.to_string())?;
    let version = server_version(kind, &program);
    println!("   {} ({version})", program.display());
    if kind == ServerKind::Roslyn {
        let status = std::process::Command::new("dotnet")
            .args(["restore", "--verbosity", "quiet"])
            .current_dir(&fx.root)
            .status()
            .map_err(|e| format!("dotnet restore: {e}"))?;
        if !status.success() {
            return Err("dotnet restore failed".into());
        }
    }
    let original = std::fs::read_to_string(&fx.main).map_err(|e| e.to_string())?;

    let mut config = SessionConfig::new(kind, program, fx.root.clone());
    config.restart.backoff = Duration::from_millis(200);
    let mut session = Session::start(config).map_err(|e| e.to_string())?;
    session.open(&fx.main, &original);

    // 1. Start-up.
    let ready = wait_until(&mut session, "initialize", |s, _| s.is_ready())?;
    println!("   ready in {}", ms(ready));

    // 2. The deliberate error.
    let main = fx.main.clone();
    let first_diagnostics = wait_until(&mut session, "first diagnostics", |s, _| {
        errors(s, &main) > 0
    })? + ready;
    for d in session.diagnostics(&fx.main) {
        println!(
            "   {:?}: {} [{:?}]",
            d.severity,
            d.message.lines().next().unwrap_or(""),
            d.range
        );
    }

    // 3. Go to definition in another file.
    let offset = find(&original, fx.greet)? + 1;
    let start = Instant::now();
    let pending = session
        .definition(&fx.main, offset)
        .ok_or("definition: not ready")?;
    let locations =
        Session::definition_locations(pending.wait(STEP_TIMEOUT).map_err(|e| e.to_string())?);
    let definition = start.elapsed();
    let location = locations.first().ok_or("definition: no location")?;
    let target_text = std::fs::read_to_string(&location.path).ok();
    let range = session
        .resolve_location(location, target_text.as_deref())
        .ok_or("definition: unresolvable")?;
    let name = location
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let snippet = target_text
        .as_deref()
        .and_then(|t| t.get(range.clone()))
        .unwrap_or("");
    println!(
        "   definition: {name} {range:?} {snippet:?} in {}",
        ms(definition)
    );
    if !name.eq_ignore_ascii_case(fx.definition_file) {
        return Err(format!(
            "definition went to {name}, expected {}",
            fx.definition_file
        ));
    }

    // 4. Completion after `greeter.` typed on a new line before the error.
    let line_start = find(&original, fx.greet)?;
    let line_start = original[..line_start].rfind('\n').map_or(0, |i| i + 1);
    let next_line = line_start + original[line_start..].find('\n').ok_or("no line end")? + 1;
    let inserted = format!("{}{}\n", fx.indent, fx.member_access);
    session.change(&fx.main, &[(next_line..next_line, inserted.clone())]);
    let cursor = next_line + inserted.len() - 1;
    let start = Instant::now();
    let mut completion_items = 0;
    let mut completion = Duration::ZERO;
    // Servers may answer the first request before they have caught up with
    // the edit; retry briefly, as an editor would on the next keystroke.
    for _ in 0..20 {
        session.poll();
        let pending = session
            .completion(&fx.main, cursor)
            .ok_or("completion: not ready")?;
        let response = pending.wait(STEP_TIMEOUT).map_err(|e| e.to_string())?;
        let entries = session.completion_entries(&fx.main, response);
        if entries
            .iter()
            .any(|e| e.label.to_lowercase().starts_with("greet"))
        {
            completion = start.elapsed();
            completion_items = entries.len();
            let labels: Vec<_> = entries.iter().take(6).map(|e| e.label.as_str()).collect();
            println!(
                "   completion: {completion_items} items in {} {labels:?}",
                ms(completion)
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if completion_items == 0 {
        return Err("completion: no `greet` member offered".into());
    }

    // 5. Cancellation: ask, cancel at once, and check the request ends.
    let pending = session
        .completion(&fx.main, cursor)
        .ok_or("cancel: not ready")?;
    pending.cancel();
    let cancel = match pending.wait(Duration::from_secs(30)) {
        Err(RequestError::Cancelled) => "cancelled".to_owned(),
        Ok(_) => "answered first".to_owned(),
        Err(error) => return Err(format!("cancel: {error}")),
    };
    println!("   cancel: {cancel}");
    session.change(
        &fx.main,
        &[(next_line..next_line + inserted.len(), String::new())],
    );

    // 6. Crash recovery: kill the process; the session restarts it, sends the
    //    open document again and diagnostics come back.
    let memory = session.pid().and_then(process_memory_mb);
    let pid_before = session.pid();
    session.kill();
    let main = fx.main.clone();
    let mut crashed = false;
    let recovery = wait_until(&mut session, "crash recovery", |s, events| {
        crashed |= events
            .iter()
            .any(|e| matches!(e, SessionEvent::Crashed { .. }));
        crashed && s.is_ready() && errors(s, &main) > 0
    })?;
    if session.pid() == pid_before {
        return Err("crash recovery: same process".into());
    }
    println!(
        "   recovered in {} (restarts: {})",
        ms(recovery),
        session.restarts()
    );

    // 7. Fix the error, save as an editor would (rust-analyzer reruns
    // `cargo check` on save; its result is what reported the error), and wait
    // for clean diagnostics. The guard puts the fixture back afterwards.
    let typo = find(&original, "totl")?;
    session.change(&fx.main, &[(typo..typo + 4, "total".to_owned())]);
    let _restore = Restore {
        path: fx.main.clone(),
        text: original.clone(),
    };
    let mut fixed_text = original.clone();
    fixed_text.replace_range(typo..typo + 4, "total");
    std::fs::write(&fx.main, &fixed_text).map_err(|e| format!("save fix: {e}"))?;
    session.save(&fx.main);
    let main = fx.main.clone();
    let fixed = wait_until(&mut session, "clean diagnostics", |s, events| {
        events
            .iter()
            .any(|e| matches!(e, SessionEvent::Diagnostics { path } if path == &main))
            && errors(s, &main) == 0
    })?;
    println!("   clean in {}", ms(fixed));

    let (sent, received) = session.message_counts();
    println!("   messages: {sent} sent, {received} received");
    session.stop(Duration::from_secs(5));

    Ok(format!(
        "| {kind} | {version} | {} | {} | {} | {} ({completion_items}) | {cancel} | {} | {} | {} |",
        ms(ready),
        ms(first_diagnostics),
        ms(definition),
        ms(completion),
        ms(recovery),
        ms(fixed),
        memory.map_or("?".to_owned(), |m| format!("{m} MB")),
    ))
}

fn server_version(kind: ServerKind, program: &Path) -> String {
    let output = std::process::Command::new(program)
        .arg("--version")
        .output();
    let text = output
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match kind {
        ServerKind::Clangd => line.trim_start_matches("clangd version ").to_owned(),
        ServerKind::RustAnalyzer => line
            .trim_start_matches("rust-analyzer ")
            .split(' ')
            .next()
            .unwrap_or(line)
            .to_owned(),
        ServerKind::Roslyn => line.split('+').next().unwrap_or(line).to_owned(),
        // 4.7.2.stable.official.ed1daf0bf
        ServerKind::Godot => line.split(".stable").next().unwrap_or(line).to_owned(),
    }
}

/// Private memory of a process and its children, for the summary table
/// (Windows only).
fn process_memory_mb(pid: u32) -> Option<u64> {
    if !cfg!(windows) {
        return None;
    }
    let output = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            // The process and its direct children: Godot's `_console.exe` is a
            // small wrapper that runs the editor as a child.
            &format!(
                "((@({pid}) + (Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid}').ProcessId) | ForEach-Object {{ (Get-Process -Id $_).PrivateMemorySize64 }} | Measure-Object -Sum).Sum"
            ),
        ])
        .output()
        .ok()?;
    let bytes: u64 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .ok()?;
    Some(bytes / (1024 * 1024))
}
