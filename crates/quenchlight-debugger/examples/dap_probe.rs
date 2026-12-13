//! POC 5: drive a real debug adapter through one debugging session and time it.
//!
//! cargo run -p quenchlight-debugger --example dap_probe -- [options] <program> <file:line>
//!
//! Launches `program` under the adapter with a breakpoint at `file:line`, then
//! checks each step: the breakpoint resolves and is hit, the stack and locals
//! can be read, step over and continue work, and the program exits. A second
//! session kills the adapter at the breakpoint to see whether the debuggee
//! survives its debugger.
//!
//! - `--adapter <exe>`: use this lldb-dap instead of searching for one.
//! - `--no-kill-test`: skip the second session.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use quenchlight_debugger::{
    AdapterKind, FileBreakpoints, Halt, LaunchConfig, Session, SessionError, SourceBreakpoint,
};

const TIMEOUT: Duration = Duration::from_secs(30);

struct Args {
    adapter: Option<PathBuf>,
    program: PathBuf,
    file: PathBuf,
    line: u32,
    kill_test: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut adapter = None;
    let mut kill_test = true;
    let mut positional = Vec::new();
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--adapter" => adapter = iter.next().map(PathBuf::from),
            "--no-kill-test" => kill_test = false,
            _ => positional.push(arg),
        }
    }
    let [program, breakpoint] = positional.as_slice() else {
        return Err(
            "usage: dap_probe [--adapter <exe>] [--no-kill-test] <program> <file:line>".into(),
        );
    };
    let (file, line) = breakpoint
        .rsplit_once(':')
        .and_then(|(file, line)| Some((file, line.parse().ok()?)))
        .ok_or_else(|| format!("expected file:line, got {breakpoint}"))?;
    Ok(Args {
        adapter,
        program: absolute(program),
        file: absolute(file),
        line,
        kill_test,
    })
}

fn absolute(path: &str) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path))
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    let args = match parse_args() {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let adapter = match args
        .adapter
        .clone()
        .map_or_else(|| AdapterKind::LldbDap.locate(), Ok)
    {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    println!("adapter: {}", adapter.display());
    println!("program: {}", args.program.display());
    println!("breakpoint: {}:{}", args.file.display(), args.line);

    let mut ok = match run_session(&adapter, &args) {
        Ok(()) => true,
        Err(error) => {
            println!("FAILED: {error}");
            false
        }
    };
    if args.kill_test {
        match kill_test(&adapter, &args) {
            Ok(()) => {}
            Err(error) => {
                println!("kill test FAILED: {error}");
                ok = false;
            }
        }
    }
    if ok {
        println!("\nall ok");
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn start(adapter: &Path, args: &Args) -> Result<(Session, Vec<String>), SessionError> {
    let mut session = Session::start(&AdapterKind::LldbDap.config(adapter), TIMEOUT)?;
    let breakpoints = session.launch(
        &LaunchConfig {
            program: args.program.clone(),
            cwd: args.program.parent().map(Path::to_path_buf),
            ..LaunchConfig::default()
        },
        &[FileBreakpoints {
            path: args.file.clone(),
            breakpoints: vec![SourceBreakpoint::at(args.line)],
        }],
    )?;
    let notes = breakpoints
        .iter()
        .map(|b| {
            format!(
                "verified={} line={:?}{}",
                b.verified,
                b.line,
                b.message
                    .as_deref()
                    .map(|m| format!(" ({m})"))
                    .unwrap_or_default()
            )
        })
        .collect();
    Ok((session, notes))
}

fn run_session(adapter: &Path, args: &Args) -> Result<(), String> {
    let started = Instant::now();
    let lap = |label: &str| {
        println!(
            "  {:>7.0} ms  {label}",
            started.elapsed().as_secs_f64() * 1000.0
        )
    };
    let fail = |step: &str, error: SessionError| format!("{step}: {error}");

    println!("\n== session");
    let (mut session, breakpoints) = start(adapter, args).map_err(|e| fail("launch", e))?;
    lap(&format!("launched; breakpoint {}", breakpoints.join(", ")));
    let capabilities = session.capabilities().clone();

    let stopped = session.wait_stopped(TIMEOUT).map_err(|e| fail("stop", e))?;
    lap(&format!("stopped: {}", stopped.reason));
    if stopped.reason != "breakpoint" {
        return Err(format!(
            "stopped for {:?}, not the breakpoint",
            stopped.reason
        ));
    }
    let thread = stopped.thread_id.ok_or("stopped event has no thread")?;

    let threads = session.threads().map_err(|e| fail("threads", e))?;
    let frames = session
        .stack_trace(thread, 20)
        .map_err(|e| fail("stackTrace", e))?;
    lap(&format!(
        "{} threads, {} frames",
        threads.len(),
        frames.len()
    ));
    for frame in frames.iter().take(3) {
        let file = frame
            .source
            .as_ref()
            .and_then(|s| s.name.clone())
            .unwrap_or_default();
        println!("             frame {} at {file}:{}", frame.name, frame.line);
    }
    let top = frames.first().ok_or("empty stack")?;
    let top_file = top
        .source
        .as_ref()
        .and_then(|s| s.path.clone())
        .unwrap_or_default();
    if top.line != args.line || !same_file(&top_file, &args.file) {
        return Err(format!(
            "top frame is {top_file}:{}, expected the breakpoint",
            top.line
        ));
    }

    let scopes = session.scopes(top.id).map_err(|e| fail("scopes", e))?;
    let locals = scopes.first().ok_or("no scopes")?;
    let variables = session
        .variables(locals.variables_reference)
        .map_err(|e| fail("variables", e))?;
    lap(&format!(
        "{} scopes, {} locals",
        scopes.len(),
        variables.len()
    ));
    for variable in variables.iter().take(5) {
        println!(
            "             {}: {} = {}",
            variable.name,
            variable.type_name.as_deref().unwrap_or("?"),
            variable.value
        );
    }

    session.step_over(thread).map_err(|e| fail("next", e))?;
    let stepped = session
        .wait_stopped(TIMEOUT)
        .map_err(|e| fail("step stop", e))?;
    let after = session
        .stack_trace(thread, 1)
        .map_err(|e| fail("stackTrace", e))?;
    let after = after.first().ok_or("empty stack after step")?;
    lap(&format!(
        "step over: {} -> {} line {}",
        stepped.reason, after.name, after.line
    ));

    let pid = session.debuggee_pid();
    // A line can map to several code locations (LLDB resolves a line with a
    // macro call to two), so continuing may stop at the same breakpoint again.
    let mut stops = 0;
    let exit = loop {
        session.continue_(thread).map_err(|e| fail("continue", e))?;
        match session
            .wait_stopped_or_exited(TIMEOUT)
            .map_err(|e| fail("continue", e))?
        {
            Halt::Exited(code) => break code,
            Halt::Terminated => break None,
            Halt::Stopped(stopped) if stops < 10 => {
                stops += 1;
                println!("             stopped again: {}", stopped.reason);
            }
            Halt::Stopped(_) => return Err("still stopping after 10 continues".into()),
        }
    };
    lap(&format!(
        "program exited with {exit:?} after {stops} more stops"
    ));

    let output: String = session
        .take_events()
        .into_iter()
        .filter_map(|message| match message {
            quenchlight_debugger::Incoming::Event { event, body } if event == "output" => {
                let category = body
                    .get("category")
                    .and_then(|c| c.as_str())
                    .unwrap_or("console");
                (category == "stdout").then(|| {
                    body.get("output")
                        .and_then(|o| o.as_str())
                        .unwrap_or_default()
                        .to_owned()
                })
            }
            _ => None,
        })
        .collect();
    let log = session.adapter_log();
    let health = session.disconnect(true, Duration::from_secs(5));
    lap(&format!("adapter ended: {health:?}"));
    if !output.is_empty() {
        println!("             program stdout: {:?}", output.trim());
    }
    for line in log.tail(5).lines() {
        println!("             adapter stderr: {line}");
    }
    if let Some(pid) = pid
        && is_running(pid)
    {
        return Err(format!("debuggee {pid} still running after disconnect"));
    }
    println!(
        "  capabilities: conditional={} logpoints={} setVariable={} cancel={} terminate={}",
        capabilities.supports_conditional_breakpoints,
        capabilities.supports_log_points,
        capabilities.supports_set_variable,
        capabilities.supports_cancel_request,
        capabilities.supports_terminate_request,
    );
    Ok(())
}

/// Kill the adapter while the debuggee is stopped at a breakpoint, and report
/// whether the debuggee is left behind.
fn kill_test(adapter: &Path, args: &Args) -> Result<(), String> {
    println!("\n== kill the adapter at a breakpoint");
    let (mut session, _) = start(adapter, args).map_err(|e| format!("launch: {e}"))?;
    session
        .wait_stopped(TIMEOUT)
        .map_err(|e| format!("stop: {e}"))?;
    let pid = session
        .debuggee_pid()
        .ok_or("adapter did not report the debuggee pid")?;
    let adapter_pid = session.adapter_pid();
    let health = session.kill();
    println!("  adapter {adapter_pid} killed: {health:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while is_running(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if is_running(pid) {
        return Err(format!("debuggee {pid} outlived its adapter"));
    }
    println!("  debuggee {pid} ended with its adapter");
    Ok(())
}

fn same_file(reported: &str, expected: &Path) -> bool {
    let normalise = |p: &Path| {
        let text = p.to_string_lossy().replace('\\', "/");
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    };
    normalise(Path::new(reported)) == normalise(expected)
}

fn is_running(pid: u32) -> bool {
    if cfg!(windows) {
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output();
        output.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
    } else {
        Path::new(&format!("/proc/{pid}")).exists()
    }
}
