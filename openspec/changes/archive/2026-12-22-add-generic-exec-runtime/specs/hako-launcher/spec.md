# Spec Delta

## ADDED Requirements

### Requirement: Direct shell-less `exec` runtime boot and ordered `pre_start` argv tasks

When `hako.json` selects `"runtime": "exec"`, `/bin/hako start` SHALL apply `env` defaults (without overwriting existing container env vars), apply `workdir` when present, execute each `pre_start` argv array sequentially via direct `execve` (no `/bin/sh`) under PID 1 supervision, aborting immediately on any non-zero exit or shutdown signal (`SIGTERM`, `SIGINT`, or `SIGQUIT`), and then spawn and supervise `command` as a child of PID 1 with zombie reaping, signal forwarding, and exit-code propagation.

#### Scenario: Generic binary boots with pre-start task and zero shell

- **WHEN** `/bin/hako start` runs with an `exec` `hako.json` defining `pre_start: [["/app/bin/setup"]]` and `command: ["/app/bin/server"]` inside a shell-less container
- **THEN** `/bin/hako` runs `/app/bin/setup` first, starts `/app/bin/server` after exit 0, reaps orphaned children, forwards `SIGTERM`/`SIGINT` to `/app/bin/server`, and exits with the server's exit status

#### Scenario: Failing `exec` pre-start task aborts primary process boot

- **WHEN** a `pre_start` command exits with a non-zero status code or a shutdown signal arrives during `pre_start`
- **THEN** `/bin/hako` does not spawn `command` and exits with a non-zero status code

### Requirement: `/bin/hako` is never a shell substitute

`/bin/hako` SHALL accept commands only as explicit argv arrays. It SHALL NOT provide a `sh -c` compatible mode, split a command string into arguments, expand variables or globs, interpret pipes or redirections, or select shell behavior from the name it is invoked as.

#### Scenario: Shell-style command string is not interpreted

- **WHEN** `/bin/hako run -- "/app/bin/server --port 8080"` is invoked with the whole command as one argument
- **THEN** `/bin/hako` treats the entire string as one executable path, fails because it does not exist, and runs nothing

#### Scenario: Invocation as `sh` gains no shell behavior

- **WHEN** `/bin/hako` is invoked through a link named `sh` with arguments `-c "/app/bin/server"`
- **THEN** it exits with a non-zero status code and does not run `/app/bin/server`

### Requirement: BEAM-only commands and flags fail clearly in `exec` mode

In `exec` mode, `/bin/hako start` SHALL accept `--skip-pre-start` and SHALL reject `--pre-start` and `--append-pre-start`, which take Elixir expressions. `/bin/hako eval` SHALL fail with a diagnostic when an `exec` manifest is selected.

#### Scenario: Elixir pre-start flag is rejected for an `exec` manifest

- **WHEN** `/bin/hako start --append-pre-start "MyApp.Release.seed()"` runs with an `exec` manifest
- **THEN** `/bin/hako` exits with a non-zero status code and a diagnostic stating the flag applies only to `beam` releases, without running `pre_start` or `command`

#### Scenario: Skip pre-start tasks for an `exec` manifest

- **WHEN** `/bin/hako start --skip-pre-start` runs with an `exec` manifest defining `pre_start`
- **THEN** `/bin/hako` starts `command` without running any `pre_start` entry

### Requirement: Ad-hoc PID 1 supervision via `hako run`

`/bin/hako` SHALL provide a `run [--config <PATH>] [--workdir <DIR>] -- <BIN> [ARGS...]` subcommand that executes the absolute path `<BIN>` with `[ARGS...]` directly via `execve` under `/bin/hako`'s PID 1 supervisor without requiring a Mix release, a `hako.json`, or a `"command"` entry. When a manifest is selected or discovered, `run` SHALL apply its `env` defaults and its `workdir` (unless `--workdir` is given), SHALL ignore its `command` and `pre_start`, and SHALL fail if the manifest is invalid.

#### Scenario: Supervise an arbitrary binary directly with `hako run`

- **WHEN** a container invokes `/bin/hako run -- /app/bin/worker --concurrency 4`
- **THEN** `/bin/hako` spawns `/app/bin/worker` with `["--concurrency", "4"]`, reaps zombies, forwards `SIGTERM`/`SIGINT`, and exits with the worker's exit code

## MODIFIED Requirements

### Requirement: PID 1 zombie reaping and graceful signal forwarding

When supervising a managed child process, `/bin/hako` SHALL reap terminated orphaned child processes (`SIGCHLD`) so zombies do not accumulate and SHALL forward `SIGTERM` and `SIGINT` to the managed process, waiting for it to exit and propagating its exit status. For `exec` manifests and `hako run`, `/bin/hako` SHALL also forward `SIGQUIT` to the managed process, and SHALL forward `SIGHUP`, `SIGUSR1`, and `SIGUSR2` to the primary process. `SIGHUP`, `SIGUSR1`, and `SIGUSR2` arriving during `pre_start` SHALL NOT be delivered to a `pre_start` task or abort startup. Signal handling for BEAM releases SHALL remain as in `v0.1.0`.

#### Scenario: Graceful shutdown on `SIGTERM`

- **WHEN** the container runtime sends `SIGTERM` to `/bin/hako` as PID 1 while BEAM or an `exec` command is running
- **THEN** `/bin/hako` forwards `SIGTERM` to the managed process, waits for graceful shutdown, and exits with that process's exit code

#### Scenario: Reap orphaned grandchild processes

- **WHEN** an external port or child process spawned inside the container exits after being reparented to PID 1
- **THEN** `/bin/hako` reaps the exited process promptly without terminating the managed process

#### Scenario: Reload signal reaches an `exec` server

- **WHEN** the container runtime sends `SIGHUP` to `/bin/hako` while an `exec` command that reloads on `SIGHUP` is running
- **THEN** the command receives `SIGHUP` and `/bin/hako` keeps supervising it

#### Scenario: Reload signal does not interrupt a migration

- **WHEN** `SIGHUP` arrives while an `exec` `pre_start` task is running
- **THEN** the task runs to completion and startup continues

### Requirement: Built-in HTTP healthcheck subcommand without `curl`

`/bin/hako` SHALL provide a `healthcheck` subcommand issuing an HTTP/1.1 `GET` over TCP using `hako.json` defaults (from either a `beam` release manifest or a generic `exec` manifest, resolved with the same discovery order as `start`) or CLI/env overrides (`--host`, `--port` / `PORT` / `4000`, `--path` / `/`, `--timeout-ms`). It SHALL exit 0 for HTTP 2xx/3xx responses and non-zero for connection errors, timeouts, or 4xx/5xx responses.

#### Scenario: Healthy HTTP endpoint returns exit code 0

- **WHEN** `/bin/hako healthcheck` connects to the running app (BEAM or generic `exec`) using `hako.json` defaults and receives HTTP 200 within the timeout
- **THEN** the command exits with status code 0

#### Scenario: Unhealthy or unreachable endpoint returns non-zero exit code

- **WHEN** the target port refuses connections, times out, or returns HTTP 500
- **THEN** `/bin/hako healthcheck` exits with a non-zero status code within the configured timeout
