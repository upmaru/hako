# Tasks

## 1. Enforce shell-less images

- [x] 1.1 Add the closure and application-tree content check to `lib/mk-image.nix` for `release` images, with no opt-out and a diagnostic naming the file and store path; verify `nix flake check path:. -L` passes for the existing BEAM fixtures and that their layer digests match those built before the check.
- [x] 1.2 Add expected-failure flake checks for an image whose closure contains `bash`, an application tree containing `bin/sh`, and a `bin/sh` symlink to `/bin/hako`; verify each fails for the intended reason on `x86_64-linux` and `aarch64-linux`.

## 2. `hako.json` config and `validate`

- [x] 2.1 Extend `launcher/src/manifest.rs` (no new Cargo dependencies) to parse `beam` and `exec` manifests, requiring absolute executable paths and rejecting unknown `exec` fields and mixed-runtime fields; verify `cargo test` covers `v0.1.0` manifests, valid `exec` manifests with and without `command`, `prestart`, `"python"` as an executable, and a missing `runtime` with `command`.
- [x] 2.2 Implement the five-step discovery order shared by `start`, `healthcheck`, `run`, and `validate`; verify `cargo test` covers each step, missing explicit paths, and no generic fallback when `RELEASE_ROOT` is set.
- [x] 2.3 Add `/bin/hako validate [--config <PATH>]` and load `exec` manifests in `healthcheck`; verify `cargo test` covers exit codes, diagnostics, and `CLI > process env > manifest.env > manifest.healthcheck > defaults` precedence.

## 3. `exec` runtime and `hako run`

- [x] 3.1 Implement `launcher/src/exec.rs` and wire `exec` into `hako start` with `env` defaults, `workdir`, sequential `pre_start`, and supervision; verify integration tests cover ordering, failing `pre_start`, shutdown during `pre_start`, graceful `SIGTERM`, and exit-code propagation.
- [x] 3.2 Forward `SIGQUIT`, `SIGHUP`, `SIGUSR1`, and `SIGUSR2` in `exec` mode; verify tests show `SIGHUP` reaches the primary process, does not interrupt `pre_start`, and that BEAM signal behavior is unchanged.
- [x] 3.3 Reject `--pre-start`, `--append-pre-start`, and `eval` in `exec` mode while supporting `--skip-pre-start`; verify tests cover each diagnostic and that nothing is executed.
- [x] 3.4 Implement `hako run [--config <PATH>] [--workdir <DIR>] -- <BIN> [ARGS...]`; verify tests cover argument passthrough, `--workdir`, use without a manifest, an invalid manifest, signals, exit codes, a whole command string passed as one argument, and invocation through a link named `sh`.

## 4. `exec` image assembly

- [x] 4.1 Extend `lib/mk-image.nix` with `app`, `packages`, `appRoot`, `config`, and inline manifest attributes, setting `HAKO_CONFIG` and running `/bin/hako validate`; verify flake checks cover image config, custom `appRoot` and `workingDir`, conflicting inputs, duplicate paths, `start` without `command`, and lower layer digests shared with `fixture-image`.
- [x] 4.2 Add the build-time runnability check for `command` and `pre_start` executables; verify expected-failure checks cover a missing file, a non-executable file, a missing script interpreter, and a `/lib64/ld-linux-*` binary, and that a static binary passes.
- [x] 4.3 Add `test/fixture_exec/` and `test/container_exec_integration.sh`, wired into `.github/workflows/ci.yml`; verify live tests on `x86_64-linux` and `aarch64-linux` cover `pre_start` success and failure, healthcheck, `hako run`, `--read-only --tmpfs /tmp`, signals, TLS and a native library, and `/bin/sh` rejection.
- [x] 4.4 Build and run minimal Bun and headless JVM images through `mkImage`; verify both pass the content check and serve `/health` on both architectures before documenting them as supported, and record the result if either fails.

## 5. Guidance and agent skill

- [x] 5.1 Write `skills/hako-shell-less/references/languages.md` covering shell-dependent features, failure behavior, and argv-based replacements for Elixir/Erlang, Python, Node.js, Bun, Go, Rust, and the JVM; verify container tests exercise the documented calls for every supported runtime, and that Python and Node.js are marked as not yet packageable or verified.
- [x] 5.2 Write `skills/hako-shell-less/SKILL.md` with the trigger description, workflow, and no-shell, no-shim, no-bypass rules; verify by giving an agent with the skill at least three tasks that invite shell use (Python, Node.js, and Elixir) and one with a dependency that needs a shell, and recording that it avoids the shell or reports the dependency.
- [x] 5.3 Link the guide and skill installation steps from `README.md`; verify the links resolve and that per-language rules are not duplicated outside the shared reference.

## 6. Consumer documentation and project rules

- [x] 6.1 Update `README.md` with guides for Rust, Go, Zig/C, and static binaries, plus Bun and headless JVM if 4.4 passes, covering `hako.json`, inline attributes, `validate`, `run`, and binaries built outside Nix; verify `mix docs --warnings-as-errors`, `mix hex.build`, and that documented options match `lib/mk-image.nix` and `/bin/hako --help`.
- [x] 6.2 Document the new content check in `CHANGELOG.md` and `README.md`, including how to trace a rejected dependency with `nix why-depends`; verify the instructions against the `bash` expected-failure fixture.
- [ ] 6.3 When archiving, update the `hako-launcher` and `nix-oci-builder` Purpose sections to include `exec` programs; verify `openspec validate --all --strict --no-interactive`.
