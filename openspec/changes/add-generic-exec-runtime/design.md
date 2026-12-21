# Design

## Context

See `proposal.md` for motivation and scope. `v0.1.0` already separates PID 1 supervision (`launcher/src/supervisor.rs`), HTTP probing (`launcher/src/healthcheck.rs`), and layered Nix `glibc` assembly (`lib/mk-image.nix`) from Mix release boot (`launcher/src/release.rs`, `lib/hako*.ex`).

The shell-less promise is currently checked only by the `fixture-image-audit` flake check. `mkImage` removes the ERTS shell wrappers, but nothing stops a consumer's dependency from adding a shell.

Cached nixpkgs 25.11 closures, inspected on 2026-12-18 for both `x86_64-linux` and `aarch64-linux`:

| Package | `bash` in runtime closure |
| --- | --- |
| `bun` 1.3.3, `jre_headless` 21.0.10 | No |
| `python3` 3.13.12, `nodejs` 22.22.2 | Yes |

This was a metadata check by package name. No images were built from these packages.

## Goals / Non-Goals

**Goals:**
- Make "no shell" a property `mkImage` enforces for every image.
- Keep `/bin/hako` linked only against Nix `glibc`, with no new Cargo dependencies.
- Preserve `v0.1.0` BEAM behavior, including releases without `hako.json` or a `"runtime"` field.
- Start and probe an `exec` image without flags, and catch broken images at build time where possible.
- Share byte-identical `baseLayer`, `launcherLayer`, and `extraLibsLayer` between BEAM and `exec` images.

**Non-Goals:**
- Shells, shell shims, `sh -c` emulation, or shell-string splitting anywhere in Hako.
- Python and Node.js packaging in this change.
- YAML or TOML parsing, multi-process supervision, or replacing language build tools.

## Decisions

### 1. `mkImage` enforces shell-less contents

- **Choice:** Compute the full closure of everything the image ships with `closureInfo`: the assembled application tree, `packages`, `extraLibs`, core libraries, launcher, and store paths referenced by `env`, `cmd`, `entrypoint`, or `labels`. Fail if an application path or a store path's `bin`, `sbin`, or `libexec` directory contains a forbidden executable or symlink (`sh`, `bash`, `dash`, `ash`, `zsh`, `ksh`, `mksh`, `fish`, `busybox`, `toybox`, `apk`, `apt`, `apt-get`, `dpkg`, `curl`, `nix`), or if any shipped store path or `lib/` directory contains `musl` (`*musl*` store paths or `lib/*musl*` libraries/loaders).
- The check is a build-time input of the application root derivation, so no image can be produced without it, and its output is not referenced by the image, so layer digests do not change. `fixture-image-audit` stays as an independent check of the final image layers.
- **Both modes:** The existing requirement already forbids shells in BEAM images, so the check applies there too. A BEAM image that already ships a shell starts failing. This belongs in the changelog.
- **No opt-out:** An option to allow a shell would make "built with Hako" say nothing about the contents.
- **Limit:** The check matches names. It prevents accidental shells and recognizable shims, and cannot prove that a renamed binary is not a shell.

### 2. No shell shim

- **Choice:** Hako provides no `/bin/sh` replacement and no language patches emulating one. `/bin/hako` takes argv arrays only.
- **Why:** A useful shim has to turn strings into running programs, which restores the shell-injection path and `/bin/sh` payload target that removing the shell closes. A partial parser would also mishandle pipes, variables, and globs.
- **What this does not claim:** An attacker with code execution inside an interpreter or the BEAM can still start programs that exist in the image. Removing the shell narrows the options; it is not a sandbox.
- **Alternative considered:** Splitting simple commands without metacharacters. Rejected because callers could not tell which strings work, and it keeps string-based execution alive.

### 3. Guidance and an agent skill cover the restrictions

- **Choice:** Keep per-language rules in one reference, `skills/hako-shell-less/references/languages.md`. `SKILL.md` gives agents the workflow and points to it, and the README links to the same file.
- **Why:** The restriction is usually met while writing code, increasingly by an agent. A skill catches it there and not at deployment. One reference prevents the docs and skill from drifting apart.
- The skill covers Python and Node.js even though `mkImage` does not package them yet, and says so. Code written now will then work once bash-free variants exist.
- The skill is distributed from the repository. It is not added to the Hex package in this change.

### 4. Unified `hako.json` (`schema_version: 1`)

- **Choice:** Use an optional `"runtime"` discriminator. Omitted means `"beam"`.

  ```json
  {
    "schema_version": 1,
    "runtime": "exec",
    "command": ["/app/bin/server", "--port", "8080"],
    "workdir": "/app",
    "pre_start": [["/app/bin/migrate", "up"]],
    "healthcheck": { "host": "127.0.0.1", "port": 8080, "path": "/health", "timeout_ms": 3000 },
    "env": { "RUST_LOG": "info" }
  }
  ```

- Read `"runtime"` first, then parse the matching structure. `exec` manifests deny unknown fields. `beam` manifests reject only `exec` fields, and otherwise ignore unknown fields as before.
- `command` is optional so `run` and `healthcheck` can use a manifest that only holds `env` and `healthcheck`. `start` requires it, and `mkImage` checks that at build time when `cmd` invokes `start`.
- Executable paths must be absolute. The image sets no `PATH`, and relative lookup combined with `workdir` is ambiguous.
- **Alternative considered:** Adding TOML or YAML crates. Rejected to keep the launcher small and the format unambiguous.

### 5. Discovery

- **Choice:** `--config`, then `HAKO_CONFIG`, then an explicitly configured release root, then an auto-detected Mix release, then a generic `hako.json` in the current directory or `/app`.
- An explicit release root never falls through to a generic manifest, so a broken BEAM image fails as it does today.
- `exec` images set `HAKO_CONFIG=<appRoot>/hako.json`, so custom `appRoot` and `workingDir` values work for both `start` and `healthcheck`.
- `healthcheck` skips missing auto-discovered files and uses its defaults, but fails on a malformed manifest or a missing explicit path.

### 6. Direct execution and signals

- **Choice:** Add `launcher/src/exec.rs`, running each argv array through `std::process::Command` under one `SupervisorSession`, so a shutdown signal between tasks is never lost.
- `SIGTERM`, `SIGINT`, and `SIGQUIT` stop startup in `exec` mode. `SIGHUP`, `SIGUSR1`, and `SIGUSR2` are delivered only to the primary process: their default action would kill a running migration.
- Use handlers, not `SIG_IGN`, for signals held back during `pre_start`, because ignored signals are inherited across `execve`.
- Extra forwarding is limited to `exec` mode. BEAM releases keep their current signal behavior.
- `--pre-start`, `--append-pre-start`, and `eval` take Elixir expressions and are rejected in `exec` mode.

### 7. `mkImage` inputs and runnability check

- **Choice:** `release != null` keeps the BEAM path. Otherwise `mkImage` needs `config` or inline manifest attributes, plus `app` and/or `packages`. Mixing modes is an error.
- `workingDir` stays the only Nix working-directory option. Programs inherit it, and the manifest's `workdir` is an optional override for checked-in files.
- Package `bin/*` entries are linked into `<appRoot>/bin`, so a checked-in manifest can use `/app/bin/<name>` without store hashes. Duplicate paths fail the build.
- `/bin/hako validate` checks the manifest. A separate step resolves each executable in the assembled tree or closure and checks its ELF interpreter or shebang. This catches binaries built on Debian or Ubuntu that expect `/lib64/ld-linux-*`.
- `lib.<system>` is evaluated per Linux system, so the builder can run that system's launcher for validation.

### 8. Fixtures

- **Choice:** Build a small standalone Rust or C fixture offline, audit it, and run live container tests on both architectures.
- Use expected-failure builds for the content check: a `bash`-dependent package, a copied `bin/sh`, and a binary with a missing interpreter.
- Build minimal Bun and headless JVM images before documenting them as supported.

## Risks / Trade-offs

- **[Existing BEAM builds may start failing]** → The failure is intentional and names the store path. Document how to find the dependency with `nix why-depends`.
- **[Useful packages are rejected because of unused scripts]** → Many nixpkgs packages reference `bash` through wrappers. Consumers can select a library output or override the package. Hako does not add exceptions.
- **[The runnability check cannot find every missing library]** → It checks interpreters, not libraries opened at runtime. Live container tests remain necessary.
- **[Agents may not load the skill]** → The build check is the enforcement. The skill only prevents wasted work.

## Follow-up

Bash-free Python and Node.js variants need their own change covering package overrides, shebang cleanup, native extension support, binary caching, and maintenance. They must pass the same check with no exception.
