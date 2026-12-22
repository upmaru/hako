# declarative-config Specification

## Purpose
Provide a single JSON-only `hako.json` configuration contract (`schema_version: 1`) supporting both `beam` and generic `exec` runtimes with deterministic discovery and build-time validation without adding extra parser dependencies to `/bin/hako`.

## Requirements

### Requirement: JSON-only `hako.json` schema supports both `beam` and `exec` runtimes

`/bin/hako` SHALL parse configuration exclusively from JSON (`hako.json`) using `schema_version: 1`. Existing Elixir manifests omitting `"runtime"` SHALL default to `"beam"`. Generic manifests setting `"runtime": "exec"` SHALL accept an optional non-empty argv array `"command"` (required by `hako start`, optional for `hako run` and `hako healthcheck`) and optional `"workdir"` (absolute path), `"pre_start"` (ordered list of non-empty argv arrays), `"healthcheck"`, and `"env"` defaults. The first element of `"command"` and of every `"pre_start"` entry SHALL be an absolute path, because `exec` images do not rely on `PATH` lookup.

#### Scenario: Load a valid `exec` runtime `hako.json`

- **WHEN** `/bin/hako` reads a `hako.json` with `"schema_version": 1`, `"runtime": "exec"`, `"command": ["/app/bin/server", "--port", "8080"]`, `"pre_start": [["/app/bin/migrate", "up"]]`, `"healthcheck": {"port": 8080, "path": "/health"}`, and `"env": {"LOG_LEVEL": "info"}`
- **THEN** `/bin/hako` accepts the manifest and uses those settings without requiring CLI flags

#### Scenario: Load an `exec` manifest omitting `command` for `hako run` or `healthcheck`

- **WHEN** `/bin/hako run -- /app/bin/worker`, `/bin/hako healthcheck`, or `/bin/hako validate` reads `{"schema_version": 1, "runtime": "exec", "healthcheck": {"port": 8080, "path": "/health"}, "env": {"LOG_LEVEL": "info"}}`
- **THEN** `/bin/hako` accepts the manifest and applies its `env` and `healthcheck` defaults, while `/bin/hako start` fails with a clear diagnostic stating `"command"` is required

#### Scenario: Preserve backwards compatibility with Elixir `schema_version: 1` manifests

- **WHEN** `/bin/hako` reads an existing `releases/<vsn>/hako.json` emitted by `Hako.step/1` without a `"runtime"` field
- **THEN** `/bin/hako` treats it as `"runtime": "beam"` and boots the Mix release identically to `v0.1.0`

#### Scenario: Reject invalid `exec` manifests cleanly

- **WHEN** a `hako.json` with `"runtime": "exec"` has an empty `"command": []` array, a blank or non-absolute executable path such as `"python"`, a string instead of an argv array in `"pre_start"`, a relative `"workdir"`, an `"env"` key that is empty or contains `=`, or an unsupported `"schema_version"`
- **THEN** `/bin/hako` writes a clear diagnostic message to stderr and exits with a non-zero status code

### Requirement: Unknown and mixed-runtime fields are rejected

`/bin/hako` SHALL reject an `exec` manifest containing any unrecognized field, at the top level or inside `"healthcheck"`, or any BEAM-only field (`"release_name"`, `"release_vsn"`, `"erts_vsn"`). It SHALL reject a `beam` manifest containing an `exec`-only field (`"command"`, `"workdir"`). Other unrecognized fields in `beam` manifests SHALL remain ignored as in `v0.1.0`.

#### Scenario: Misspelled field cannot silently skip a pre-start task

- **WHEN** `/bin/hako validate` or `/bin/hako start` reads an `exec` manifest containing `"prestart": [["/app/bin/migrate"]]`
- **THEN** `/bin/hako` writes a diagnostic naming `prestart` to stderr, exits with a non-zero status code, and does not start `command`

#### Scenario: Manifest omitting `runtime` while using `command` explains the mistake

- **WHEN** `/bin/hako` reads a manifest with `"command"` but no `"runtime"` field
- **THEN** `/bin/hako` exits with a non-zero status code and a diagnostic telling the user to set `"runtime": "exec"`

### Requirement: Deterministic `hako.json` discovery and explicit `--config` / `HAKO_CONFIG` override

`/bin/hako` SHALL resolve its manifest in this order:

1. `--config <PATH>`.
2. `HAKO_CONFIG`.
3. When `--release-root` or `RELEASE_ROOT` is set, the optional `releases/<vsn>/hako.json` of that Mix release only, without continuing to steps 4 or 5.
4. The optional `releases/<vsn>/hako.json` of a Mix release (`releases/start_erl.data`) found in the current working directory or `/app`.
5. `hako.json` in the current working directory, then `/app/hako.json`.

When an explicit `--config` or `HAKO_CONFIG` path does not exist or is invalid, `/bin/hako` SHALL fail clearly instead of falling back. An explicitly selected `exec` manifest SHALL select `exec` mode even if a Mix release is present. An explicitly selected `beam` manifest SHALL replace `releases/<vsn>/hako.json` while the release layout is still resolved as in `v0.1.0`.

#### Scenario: Discover `/app/hako.json` automatically in a generic container

- **WHEN** `/bin/hako start` or `/bin/hako healthcheck` runs with no `--config`, `HAKO_CONFIG`, `--release-root`, or `RELEASE_ROOT` in a container that has `/app/hako.json` and no `releases/start_erl.data`
- **THEN** `/bin/hako` loads `/app/hako.json` automatically

#### Scenario: Missing explicit `--config` path fails closed

- **WHEN** a caller invokes `/bin/hako start --config /missing/hako.json`
- **THEN** `/bin/hako` writes a diagnostic naming `/missing/hako.json` to stderr and exits with a non-zero status code

#### Scenario: Broken BEAM image does not fall back to a generic manifest

- **WHEN** `/bin/hako start` runs with `RELEASE_ROOT` set to a directory lacking `releases/start_erl.data` while `/app/hako.json` exists
- **THEN** `/bin/hako` reports the missing Mix release layout and exits with a non-zero status code, as in `v0.1.0`

### Requirement: Build-time configuration validation via `hako validate`

`/bin/hako` SHALL provide a `validate [--config <PATH>]` subcommand that discovers or loads `hako.json`, runs full schema and field validation, exits `0` on valid configuration, and exits non-zero with a clear stderr diagnostic on any error. `validate` checks the manifest only; `mkImage` separately checks that the named executables exist and can run.

#### Scenario: Validate a well-formed `hako.json`

- **WHEN** `/bin/hako validate --config /path/to/hako.json` runs against a valid `beam` or `exec` manifest
- **THEN** the command exits with status code 0

#### Scenario: Reject a malformed `hako.json` during image build

- **WHEN** `/bin/hako validate --config /path/to/broken.json` runs against invalid JSON or invalid schema fields
- **THEN** the command prints an actionable error to stderr and exits with a non-zero status code
