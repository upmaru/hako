# hako-launcher Specification

## Purpose

Boot any Elixir Mix release directly via `erlexec` inside a shell-less Linux container while reading `releases/<vsn>/hako.json`, providing PID 1 signal handling and zombie reaping, running ordered pre-start release tasks, and executing built-in HTTP healthchecks without `/bin/sh` or `curl`.

## Requirements

### Requirement: Direct shell-less Mix release boot via `erlexec`

The `/bin/hako` launcher SHALL resolve the release version, ERTS directory, `sys.config`, `vm.args`, boot files, and optional `releases/<vsn>/hako.json` manifest from `RELEASE_ROOT` and invoke `erts-*/bin/erlexec` directly without `/bin/sh`. It SHALL configure `ROOTDIR`, `BINDIR`, `EMU`, `PROGNAME`, `RELEASE_ROOT`, `RELEASE_NAME`, `RELEASE_VSN`, `RELEASE_TMP`, and `RELEASE_BOOT_SCRIPT` so `config/runtime.exs` evaluates identically to `bin/<app> start`.

#### Scenario: Start an Elixir release using `hako.json` without `/bin/sh`

- **WHEN** `/bin/hako start` runs in a container containing a Mix release with `releases/<vsn>/hako.json` and no `/bin/sh` binary
- **THEN** BEAM boots directly through `erlexec`, evaluates `config/runtime.exs` from current environment variables, and serves traffic

#### Scenario: Missing or malformed release layout fails clearly

- **WHEN** `RELEASE_ROOT` lacks `releases/start_erl.data`, has malformed `hako.json`, or lacks `erts-*/bin/erlexec`
- **THEN** `/bin/hako` writes a clear diagnostic message to stderr and exits with a non-zero status code

### Requirement: PID 1 zombie reaping and graceful signal forwarding

When supervising the BEAM child process, `/bin/hako` SHALL reap terminated orphaned child processes (`SIGCHLD`) so zombies do not accumulate and SHALL forward `SIGTERM` and `SIGINT` to the managed BEAM process, waiting for it to exit and propagating its exit status.

#### Scenario: Graceful shutdown on `SIGTERM`

- **WHEN** the container runtime sends `SIGTERM` to `/bin/hako` as PID 1 while BEAM is running
- **THEN** `/bin/hako` forwards `SIGTERM` to BEAM, waits for graceful shutdown, and exits with BEAM’s exit code

#### Scenario: Reap orphaned grandchild processes

- **WHEN** an external port or child process spawned inside the container exits after being reparented to PID 1
- **THEN** `/bin/hako` reaps the exited process promptly without terminating BEAM

### Requirement: Ordered pre-start tasks and one-off `eval` subcommand

`/bin/hako` SHALL execute `pre_start` Elixir expressions sequentially from `hako.json` (or `--pre-start <expr>` CLI overrides) before starting the main release, and SHALL provide a standalone `eval <expr>` subcommand. Each expression SHALL run via `erlexec` with `start_clean` and `config/runtime.exs`; any non-zero exit SHALL abort startup immediately without launching the server.

#### Scenario: Pre-start migration succeeds before server start

- **WHEN** `/bin/hako start` runs with `pre_start: ["MyApp.Release.migrate()"]` and the expression exits with status 0
- **THEN** `/bin/hako` proceeds to start the main release server

#### Scenario: Failing pre-start task aborts server boot

- **WHEN** a pre-start expression exits with a non-zero status code
- **THEN** `/bin/hako` does not start the main release and exits with the failing task’s non-zero status code

#### Scenario: Standalone `eval` runs one expression and exits

- **WHEN** `/bin/hako eval "MyApp.Release.setup()"` runs
- **THEN** `/bin/hako` evaluates the expression with `config/runtime.exs` loaded and exits with BEAM’s status code

### Requirement: Built-in HTTP healthcheck subcommand without `curl`

`/bin/hako` SHALL provide a `healthcheck` subcommand issuing an HTTP/1.1 `GET` over TCP using `hako.json` defaults or CLI/env overrides (`--host`, `--port` / `PORT` / `4000`, `--path` / `/`, `--timeout-ms`). It SHALL exit 0 for HTTP 2xx/3xx responses and non-zero for connection errors, timeouts, or 4xx/5xx responses.

#### Scenario: Healthy HTTP endpoint returns exit code 0

- **WHEN** `/bin/hako healthcheck` connects to the running app and receives HTTP 200 within the timeout
- **THEN** the command exits with status code 0

#### Scenario: Unhealthy or unreachable endpoint returns non-zero exit code

- **WHEN** the target port refuses connections, times out, or returns HTTP 500
- **THEN** `/bin/hako healthcheck` exits with a non-zero status code within the configured timeout
