# Proposal

## Why

Hako's PID 1 supervisor, bounded-timeout HTTP healthcheck, and layered `nix2container` `glibc` OCI builder are mostly language-agnostic, yet `/bin/hako` currently only boots Elixir Mix releases (`releases/start_erl.data` + `releases/<vsn>/hako.json`) and `mkImage` assumes a Mix release directory. A generic `exec` runtime mode and a JSON-only `hako.json` manifest let teams package other self-contained Linux programs on the same shell-less, non-root `glibc` foundation.

Widening the scope also puts Hako's main promise at risk: many runtimes bring a shell with them as a dependency. Today only the fixture image is audited. This change makes `mkImage` enforce the promise for every image, so "shell-less" is a build guarantee and not a convention.

## What Changes

- **Enforced shell-less images (`lib.<system>.mkImage`):**
  - Fail the Nix build if any shipped file tree or store path, including transitive dependencies, contains a shell, shell shim, package manager, or `curl`. This applies to BEAM and `exec` images and cannot be disabled.
  - Never provide a shell shim, a `sh -c` compatible mode, or command-string splitting in `/bin/hako`.
- **JSON-only configuration (`hako.json`, no new parser dependencies):**
  - Support `runtime: "exec"` (argv `command`, sequential argv `pre_start` tasks, optional `workdir`, `healthcheck`, and `env` defaults) alongside `runtime: "beam"` under `schema_version: 1`.
  - Load the manifest from `--config` / `HAKO_CONFIG`, the Mix release's `releases/<vsn>/hako.json`, or a generic `hako.json` in the current directory or `/app`.
  - Reject unknown fields in `exec` manifests, so a typo such as `prestart` cannot silently skip a migration.
  - Add `/bin/hako validate [--config <PATH>]` for image builds and CI.
- **Generic PID 1 execution in `/bin/hako`:**
  - `hako start` with `runtime: "exec"` runs `pre_start` commands in order via direct `execve`, aborts on failure or shutdown, then supervises `command` with zombie reaping, signal forwarding, and exit-code propagation.
  - Forward `SIGQUIT`, `SIGHUP`, `SIGUSR1`, and `SIGUSR2` in `exec` mode, which non-BEAM servers use for draining, reloading, and diagnostics.
  - Add `hako run [--config <PATH>] [--workdir <DIR>] -- <BIN> [ARGS...]` for ad-hoc supervision.
  - Reuse `/bin/hako healthcheck` (CLI > container env > manifest `env` > manifest `healthcheck` > defaults) for both runtimes.
- **Generic image assembly in `lib.<system>.mkImage`:**
  - Accept `app` and/or `packages` with either a checked-in `config = ./hako.json;` or inline attributes (`command`, `preStart`, `healthcheck`, `manifestEnv`), while `env` keeps setting OCI `Config.Env`.
  - Check at build time that configured executables exist and that their ELF or script interpreters are in the image.
  - Share the same lower runtime layers between BEAM and `exec` images.
- **Guidance for developers and agents:**
  - Document which language features need a shell, how they fail, and what to use instead.
  - Ship an agent skill (`skills/hako-shell-less/`) so agents avoid shell-dependent code when targeting Hako images.
- **Verification and documentation:**
  - Add a non-Elixir fixture tested in `nix flake check` and live containers on `x86_64-linux` and `aarch64-linux`.
  - Document Rust, Go, Zig/C, and static binaries, plus Bun and headless JVM once their images pass the same checks.

**Current state vs. proposed work:**
- Current state (`v0.1.0`): `:hako` Hex package, BEAM-only `/bin/hako`, `lib.<system>.mkImage` for Mix releases, Elixir fixture app, and green multi-arch CI. The shell-less audit covers only the fixture images.
- Proposed work (`v0.2.0` candidate): everything listed above.

**Compatibility:** `Hako.step/1`, existing `hako.json` files, BEAM boot behavior, and existing `mkImage { release = ...; }` calls stay the same, with one deliberate exception. A BEAM image that already contains a shell through one of its dependencies violates the existing specification, and will now fail to build with a diagnostic naming the cause.

**Non-goals:**
- Adding a shell, a shell shim, or language patches that emulate shell behavior. Code that needs a shell must change or use a different base image.
- Packaging Python or Node.js in this change. Their nixpkgs 25.11 packages depend on `bash`, so the new check rejects them. Bash-free variants are follow-up work; the guidance and skill cover both languages now.
- Adding YAML/TOML parsers or other configuration formats.
- Turning `hako` into a polyglot build system. Compilers and package managers stay in the consuming repository.
- Multi-process orchestration. Hako supervises one primary process with sequential `pre_start` tasks.

## Capabilities

### New Capabilities

- `declarative-config`: JSON-only `hako.json` discovery, strict validation (`hako validate`), and a unified `beam` / `exec` manifest contract.
- `shell-less-guidance`: Documentation and an agent skill covering shell-dependent language features and their replacements.

### Modified Capabilities

- `hako-launcher`: Add `exec` support to `hako start`, ad-hoc `hako run`, wider signal forwarding for `exec` programs, generic manifest discovery, and an explicit ban on shell behavior.
- `nix-oci-builder`: Enforce shell-less contents for every image, and package non-Elixir programs via `app`/`packages` with a manifest and build-time runnability checks.

## Impact

- **Rust launcher (`launcher/`):** No new Cargo dependencies. Extend `src/manifest.rs`, `src/supervisor.rs`, and `src/main.rs`, add `src/exec.rs`, and add unit and integration tests.
- **Nix OCI builder (`lib/mk-image.nix`, `flake.nix`):** Add the content check, `exec` inputs, runnability check, fixture image, and negative build tests.
- **Docs and skill (`README.md`, `docs/`, `skills/`):** Add packaging guides, the shell-less guide, and the agent skill.
- **CI (`test/`, `.github/workflows/ci.yml`):** Run live container tests for the `exec` image on both architectures.
- **Project rules (`AGENTS.md`, `openspec/config.yaml`):** Widen the scope from Elixir Mix releases to self-contained Linux programs, and record the no-shell, no-shim rule.
- **Elixir Hex package (`lib/hako*.ex`, `mix.exs`):** No breaking changes; `:hako` stays a build-time dependency.
