# mix-release-step Specification

## Purpose

Provide a thin Elixir Mix release step (`:hako` Hex package) that hooks into `mix release` without generating shell scripts, validates release-level Hako configuration in `mix.exs`, and writes a declarative `releases/<vsn>/hako.json` manifest for the runtime launcher.

## Requirements

### Requirement: Mix release step emits a versioned `hako.json` manifest

`Hako.step/1` SHALL run inside `mix release` (`steps: [:assemble, &Hako.step/1]`) and write a JSON manifest at `releases/<vsn>/hako.json` containing the schema version, release name, release version, ERTS version, ordered `pre_start` Elixir expressions, default `healthcheck` settings (`host`, `port`, `path`, `timeout_ms`), and optional default `env` entries. It SHALL preserve Mix’s assembled `.boot`, `sys.config`, `vm.args`, ERTS, and consolidated protocols untouched.

#### Scenario: Assemble a release with `include_executables_for: []` and `Hako.step/1`

- **WHEN** an Elixir project configures `include_executables_for: []`, `steps: [:assemble, &Hako.step/1]`, and `hako: [pre_start: ["MyApp.Release.migrate()"], healthcheck: [path: "/health", port: 4000]]` and runs `mix release`
- **THEN** the assembled release contains `releases/<vsn>/hako.json` with those validated fields and no generated `bin/<app>` shell wrapper scripts

#### Scenario: Reject invalid `hako:` configuration at release build time

- **WHEN** `hako:` configuration contains non-string `pre_start` entries, an invalid healthcheck port, or a healthcheck path not starting with `/`
- **THEN** `Hako.step/1` raises a descriptive `Mix.Error` and aborts `mix release` before producing a broken manifest

### Requirement: Release step warns or fails cleanly if shell scripts are left enabled

When `include_executables_for` is non-empty on a release using `Hako.step/1`, `Hako.step/1` SHALL either reject the misconfiguration when `strict_shellless: true` is set or emit a clear warning and omit/strip generated `bin/<app>` scripts only when explicitly configured, keeping release ownership explicit.

#### Scenario: Enforce shell-less release configuration in strict mode

- **WHEN** a release configures `strict_shellless: true` without setting `include_executables_for: []`
- **THEN** `Hako.step/1` fails `mix release` with an actionable message instructing the caller to set `include_executables_for: []`

### Requirement: Hex package carries zero runtime application footprint

The `:hako` Hex package SHALL be usable with `runtime: false` and SHALL NOT start an OTP application or add runtime dependencies to the assembled BEAM release.

#### Scenario: Assembled release excludes `:hako` from runtime applications

- **WHEN** a project declares `{:hako, "~> 0.1", runtime: false}` and builds a production release
- **THEN** `:hako` is absent from the release’s runtime application list while `releases/<vsn>/hako.json` is present
