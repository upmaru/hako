# Tasks

## 1. Thin Elixir Hex package (`:hako`) and `hako.json` manifest

- [x] 1.1 Create `mix.exs`, `lib/hako.ex`, and `lib/hako/manifest.ex` implementing `Hako.step/1` (`steps: [:assemble, &Hako.step/1]`) that validates `hako:` options (`pre_start`, `healthcheck`, `env`, `strict_shellless`) and emits `releases/<vsn>/hako.json` (`schema_version: 1`); verify `mix test` covers valid manifest generation, invalid config errors, `strict_shellless` enforcement, and `runtime: false` zero-runtime-app footprint.

## 2. Flake scaffold and Rust PID 1 launcher (`/bin/hako`)

- [x] 2.1 Create `flake.nix`, `flake.lock`, and `launcher/` Rust crate (`Cargo.toml`, `Cargo.lock`, `src/main.rs`) built via `rustPlatform.buildRustPackage` against Nix `glibc` for `x86_64-linux` and `aarch64-linux`; verify `nix build .#launcher` succeeds and `ldd` confirms dynamic linkage only against Nix `glibc` (zero `musl`).
- [x] 2.2 Implement `releases/start_erl.data` + `releases/<vsn>/hako.json` parsing (with schema version validation and CLI flag overrides) and direct `erts-*/bin/erlexec` invocation for `start`, `--pre-start`, and `eval` without `/bin/sh`, preserving `config/runtime.exs` (`Config.Provider`) and `vm.args`; verify unit and fixture release tests confirm `runtime.exs` env vars load in both `eval`/`pre-start` and `start`, failing pre-start aborts boot with non-zero exit, and malformed manifests report clear stderr diagnostics.
- [x] 2.3 Implement PID 1 zombie reaping (`SIGCHLD` / `waitpid`), `SIGTERM`/`SIGINT` forwarding to BEAM with exit-code propagation, and the built-in TCP HTTP/1.1 `healthcheck` subcommand (`--host`, `--port`, `--path`, `--timeout-ms`); verify tests covering graceful `SIGTERM` drain, zombie reaping, HTTP 200 exit 0, and timeout/500/refused non-zero exit.

## 3. Nix `glibc` OCI image builder (`lib/mk-image.nix`)

- [x] 3.1 Implement `lib.<system>.mkImage` using `nix2container` with separated runtime base layers (`glibc` + NSS DNS libs, `cacert`, `tzdata`, `/bin/hako`, `extraLibs`), minimal `/etc/passwd`, `/etc/group`, `/etc/nsswitch.conf`, non-root `User` (`1001:1001`), writable `/tmp` and `RELEASE_TMP`, and configurable `Entrypoint`/`Cmd`/`Env`/`Ports`; verify `nix build` produces a valid OCI image with `copyTo` output and zero `/bin/sh`, `apk`, `apt`, `curl`, or `musl` files in the image manifest.
- [x] 3.2 Add a fixture Elixir Mix release in `test/fixture_app/` using `{:hako, path: "../..", runtime: false}`, `include_executables_for: []`, `Hako.step/1`, `config/runtime.exs`, a `pre_start` task, an HTTP endpoint, and a native library/TLS check packaged through `mkImage`; verify running the built OCI image passes `pre_start`, `runtime.exs` env injection, `/bin/hako healthcheck`, `SIGTERM` graceful exit, read-only rootfs with `/tmp` tmpfs, and rejects `/bin/sh` execution.

## 4. Multi-arch CI, caching, and documentation

- [x] 4.1 Add `.github/workflows/ci.yml` running on native `x86_64-linux` and `aarch64-linux` runners to execute `mix test`, `cargo test`, `nix flake check`, container integration tests on the fixture OCI image, and Nix binary cache push for `packages.<system>.launcher`; verify CI passes green on both architectures.
- [x] 4.2 Verify the Hex workload identity release pipeline (`.github/workflows/release.yml`, `release` GitHub environment restricted to `main`, `@version` in `mix.exs`, `ex_doc` package metadata, and `CHANGELOG.md` dated entry) with `mix hex.build` and a dry-run check of `.github/scripts/*` before cutting the first `release/0.1.0` PR to `main`.
- [x] 4.3 Document consumer usage in `README.md` (`mix.exs` `{:hako, "~> 0.1", runtime: false}` + `Hako.step/1`, pinning `github:upmaru/hako/v<version>` in `flake.lock`, calling `mkImage` with `extraLibs`, and pushing via `copyTo` + multi-arch manifest merge) and verify the documented example matches `Hako.step/1` and `lib/mk-image.nix`.
