# Changelog

All notable changes to this project will be documented in this file.

## 0.2.0 — 2026-12-22

### Breaking Changes

- **`mkImage` now enforces shell-less contents on every build (BEAM and `exec`) with no opt-out.** `lib.<system>.mkImage` inspects the staged application tree and the full Nix runtime closure (including transitive dependencies of `release`, `app`, `packages`, `extraLibs`, and store paths referenced by `env`, `cmd`, `entrypoint`, or `labels`) and fails the build if any contains a shell (`sh`, `bash`, `dash`, `ash`, `zsh`, `ksh`, `mksh`, `fish`), shell substitute (`busybox`, `toybox`), package manager (`apk`, `apt`, `apt-get`, `dpkg`, `nix`), `curl`, or `musl` store path / library. Existing BEAM images that accidentally pulled in a shell via a dependency will now fail to build with a diagnostic naming the forbidden file and store path; trace the dependency chain with `nix why-depends <input-store-path> <forbidden-store-path>` (see the [Shell-Less Content Check](README.md#shell-less-content-check) section in `README.md`).

### Added

- **Generic `exec` runtime in `/bin/hako`:**
  - Unified JSON-only `hako.json` (`schema_version: 1`) supporting `"runtime": "exec"` alongside `"runtime": "beam"` (default when omitted) with no new Cargo dependencies.
  - Strict unknown-field and mixed-runtime validation, deterministic five-step manifest discovery (`--config`, `HAKO_CONFIG`, explicit `RELEASE_ROOT`, auto-detected Mix release, `./hako.json` / `/app/hako.json`), and `/bin/hako validate [--config <PATH>]`.
  - Sequential `pre_start` argv execution, `workdir` and `env` defaults, `SIGQUIT`/`SIGHUP`/`SIGUSR1`/`SIGUSR2` signal forwarding for `exec` programs (holding back reload signals during `pre_start` without `SIG_IGN`), `--skip-pre-start`, and ad-hoc PID 1 supervision via `/bin/hako run [--config <PATH>] [--workdir <DIR>] -- <BIN> [ARGS...]`.
  - Shared `/bin/hako healthcheck` for both BEAM and `exec` images.
- **Generic OCI image assembly in `lib.<system>.mkImage`:**
  - Package non-Elixir Linux programs via `app`, `packages` (linking `bin/*` into `<appRoot>/bin`), `appRoot`, and either `config = ./hako.json;` or inline attributes (`command`, `preStart`, `healthcheck`, `manifestEnv`), sharing identical lower runtime layers with BEAM images.
  - Build-time `/bin/hako validate` and runnability checks catching missing files, non-executable files, missing script interpreters, and missing ELF dynamic interpreters (such as `/lib64/ld-linux-*`), while accepting statically linked binaries.
  - Multi-arch `exec` fixture, live container integration suite (`test/container_exec_integration.sh`), and verified support for Rust, Go, C/Zig, static binaries, Bun (`pkgs.bun`), and headless JVM (`pkgs.jre_headless`).
- **Shell-less guidance and agent skill:**
  - Added shared language reference (`skills/hako-shell-less/references/languages.md`) and agent skill (`skills/hako-shell-less/SKILL.md`).

## 0.1.0 — 2026-12-18

- Added `:hako` Mix release step (`Hako.step/1`) and validated `releases/<vsn>/hako.json` (`schema_version: 1`) manifest generator with `strict_shellless` enforcement and zero runtime OTP footprint.
- Added `/bin/hako` Rust PID 1 launcher dynamically linked against Nix `glibc` with direct `erlexec` boot, `config/runtime.exs` and `vm.args` parity, sequential `pre_start` tasks, `eval`, zombie reaping, `SIGTERM`/`SIGINT` forwarding, and built-in HTTP/1.1 `healthcheck`.
- Added Nix Flake (`packages.<system>.launcher`, `lib.<system>.mkImage`) using `nix2container` for layered, non-root, shell-less `glibc` OCI images on `x86_64-linux` and `aarch64-linux`.
- Added fixture Mix release, multi-arch GitHub Actions CI, and Hex workload identity release pipeline.
