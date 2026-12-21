use crate::manifest::{ExecManifest, Manifest};
use crate::supervisor::{SignalMode, SupervisorSession};
use std::collections::BTreeMap;
use std::env;
use std::path::Path;
use std::process::Command;

/// Runs an `exec` manifest under PID 1 supervision: applies `env` defaults and
/// optional `workdir`, executes `pre_start` argv entries sequentially (unless
/// `skip_pre_start` is true), aborts on any non-zero exit or shutdown signal,
/// then supervises `command` with full exec signal forwarding.
pub fn run_start(manifest: &ExecManifest, skip_pre_start: bool) -> Result<i32, String> {
    let command = manifest.command.as_ref().ok_or_else(|| {
        "exec manifest requires \"command\" for `hako start`".to_string()
    })?;

    let workdir = manifest.workdir.as_deref().map(Path::new);
    let session = SupervisorSession::start_with_mode(SignalMode::Exec)?;

    if !skip_pre_start {
        for (task_idx, argv) in manifest.pre_start.iter().enumerate() {
            if let Some(sig) = session.shutdown_signal() {
                eprintln!(
                    "hako: received shutdown signal {} before pre_start[{}]; aborting start",
                    sig, task_idx
                );
                return Ok(128 + sig);
            }

            let mut cmd = build_command(argv, &manifest.env, workdir);
            let outcome = session.run(&mut cmd)?;

            if let Some(sig) = outcome.shutdown_signal.or_else(|| session.shutdown_signal()) {
                eprintln!(
                    "hako: received shutdown signal {} during pre_start[{}]; aborting start",
                    sig, task_idx
                );
                return Ok(if outcome.exit_code != 0 {
                    outcome.exit_code
                } else {
                    128 + sig
                });
            }

            if outcome.exit_code != 0 {
                eprintln!(
                    "hako: pre_start[{}] ({:?}) failed with exit code {}; aborting start",
                    task_idx, argv[0], outcome.exit_code
                );
                return Ok(outcome.exit_code);
            }
        }
    }

    // Drop any SIGHUP/SIGUSR1/SIGUSR2 bytes queued during pre_start so they do
    // not fire spuriously on the primary process. Shutdown signals are tracked
    // atomically in session.shutdown_signal() and are preserved.
    session.drain_pending_pipe();

    if let Some(sig) = session.shutdown_signal() {
        eprintln!(
            "hako: received shutdown signal {} before starting command; aborting start",
            sig
        );
        return Ok(128 + sig);
    }

    let mut cmd = build_command(command, &manifest.env, workdir);
    let outcome = session.run_primary(&mut cmd)?;
    Ok(outcome.exit_code)
}

/// Runs an ad-hoc absolute executable `<BIN> [ARGS...]` directly via `execve`
/// under PID 1 supervision. Applies optional manifest `env` defaults and
/// `workdir` (overridden by `cli_workdir`), ignoring any manifest `command` or
/// `pre_start`.
pub fn run_adhoc(
    argv: &[String],
    manifest: Option<&Manifest>,
    cli_workdir: Option<&Path>,
) -> Result<i32, String> {
    if argv.is_empty() {
        return Err("run requires an executable path after `--`".to_string());
    }

    let bin = &argv[0];
    if bin.trim().is_empty() || !bin.starts_with('/') || bin.contains('\0') {
        return Err(format!(
            "run requires an absolute executable path, got {:?}",
            bin
        ));
    }

    for (idx, arg) in argv.iter().enumerate().skip(1) {
        if arg.contains('\0') {
            return Err(format!("run argument [{}] cannot contain NUL bytes", idx));
        }
    }

    let empty_env = BTreeMap::new();
    let env_defaults = manifest.map(Manifest::env).unwrap_or(&empty_env);
    let manifest_workdir = match manifest {
        Some(Manifest::Exec(exec)) => exec.workdir.as_deref().map(Path::new),
        _ => None,
    };
    let workdir = cli_workdir.or(manifest_workdir);

    let session = SupervisorSession::start_with_mode(SignalMode::Exec)?;
    let mut cmd = build_command(argv, env_defaults, workdir);
    let outcome = session.run_primary(&mut cmd)?;
    Ok(outcome.exit_code)
}

fn build_command(
    argv: &[String],
    env_defaults: &BTreeMap<String, String>,
    workdir: Option<&Path>,
) -> Command {
    let mut cmd = Command::new(&argv[0]);
    if argv.len() > 1 {
        cmd.args(&argv[1..]);
    }
    for (k, v) in env_defaults {
        if env::var_os(k).is_none() {
            cmd.env(k, v);
        }
    }
    if let Some(dir) = workdir {
        cmd.current_dir(dir);
    }
    cmd
}
