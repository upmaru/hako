# Proposal

## Why

Elixir/BEAM applications packaged in Alpine containers suffer from two recurring problems: upstream `apk` package bumps break pinned Elixir/OTP CI and Docker builds overnight, and Alpine’s `musl` libc breaks compatibility with `glibc`-linked host libraries (such as NVIDIA/CUDA drivers) and native prebuilt extensions while still shipping `/bin/sh`, `apk`, and `curl` in the runtime image. Meanwhile, standard `mix release` shell scripts (`bin/<app>`, `erts-*/bin/erl`) require `/bin/sh`, preventing teams from dropping a Mix release directly into a shell-less image, and self-extracting CLI wrappers like Burrito break read-only filesystems and OCI layer caching.

## What Changes

- Create a thin Elixir Hex package (`{:hako, "~> 0.1", runtime: false}`) that hooks into `mix release` via `include_executables_for: []` and `steps: [:assemble, &Hako.step/1]`, validates `hako:` release configuration in `mix.exs` (`pre_start`, `healthcheck`, `env`), and writes a versioned `releases/<vsn>/hako.json` manifest into the assembled release without replacing Mix’s OTP boot/protocol-consolidation assembly.
- Create a generic, minimal Rust PID 1 launcher (`/bin/hako`, dynamically linked against Nix `glibc`) that:
  - Reads `releases/<vsn>/hako.json` (with CLI flag overrides) and boots any Elixir Mix release directly through `erts-*/bin/erlexec` without `/bin/sh`, preserving `config/runtime.exs` (`Config.Provider`), `vm.args`, and release environment variables.
  - Acts as PID 1 (reaping zombie processes and forwarding `SIGTERM`/`SIGINT` to BEAM for graceful shutdown).
  - Runs ordered pre-start release tasks (such as Ecto migrations) before starting the main release, failing fast on non-zero exit.
  - Provides built-in `eval` and HTTP `healthcheck` subcommands so runtime images need neither `/bin/sh` nor `curl`.
- Create a reusable Nix Flake OCI builder (`lib.<system>.mkImage` using `nix2container`) for `x86_64-linux` and `aarch64-linux` that:
  - Packages a compiled Elixir Mix release, `/bin/hako`, exact Nix `glibc` + runtime shared-library closures (plus caller-supplied `extraLibs` such as `libsodium` or `openssl`), `cacert`, `tzdata`, non-root user/group entries, and writable temp directories into a shell-less layered OCI image.
  - Separates stable runtime base layers from the application release layer and supports direct daemonless registry push via `copyTo` (`skopeo`).
  - Ships via versioned Git tags (`flake.lock` + prebuilt Nix cache for `packages.<system>.launcher`) alongside the `:hako` Hex package.

**Current state vs. remaining work:**
- Current state: Repository contains only `LICENSE`, `README.md`, `AGENTS.md`, and OpenSpec scaffolding. No Hex package, Rust launcher, Nix flake, or CI workflow exists yet.
- Remaining work: `:hako` Elixir release step and manifest generator (`mix.exs`, `lib/hako.ex`), Rust PID 1 launcher (`launcher/`), Nix flake + `lib/mk-image.nix`, fixture Mix release end-to-end container verification, and GitHub Actions CI for `x86_64-linux` and `aarch64-linux`.

**Non-goals:**
- Replacing Mix’s OTP `.boot` script generation, protocol consolidation, or `Config.Provider` assembly.
- Self-extracting single-file CLI packaging (Burrito’s domain) or pure-Elixir OCI assembly without Nix.
- Static `musl` builds or Alpine base images.
- Embedding an interactive shell, `curl`, package manager, or Nix daemon inside runtime images.
- Application-specific logic, migrations, or secrets inside `hako` (owned by each consuming Elixir repository).

## Capabilities

### New Capabilities

- `mix-release-step`: Thin `:hako` Hex package hooking into `mix release` (`include_executables_for: []`) to validate `hako:` config and emit `releases/<vsn>/hako.json`.
- `hako-launcher`: Shell-less Rust PID 1 launcher (`/bin/hako`) that reads `hako.json`, boots any Elixir Mix release directly via `erlexec`, runs ordered pre-start tasks, handles signals and zombie reaping, and executes built-in HTTP healthchecks.
- `nix-oci-builder`: Reusable `nix2container`-based Nix Flake library (`mkImage`) producing layered, non-root, shell-less `glibc` OCI images for `x86_64-linux` and `aarch64-linux` BEAM releases.

### Modified Capabilities

None. This is the initial specification for `upmaru/hako`.

## Impact

- **Repository (`upmaru/hako`):** `mix.exs` + `lib/` (Hex package `:hako`), `flake.nix` + `flake.lock`, `launcher/` (Rust crate), `lib/mk-image.nix`, fixture Mix release integration test suite, and `.github/workflows/ci.yml` targeting native `x86_64-linux` and `aarch64-linux` runners.
- **Consuming Elixir applications:** Add `{:hako, "~> 0.1", runtime: false}` in `mix.exs` with `include_executables_for: []` and `steps: [:assemble, &Hako.step/1]`, pin `github:upmaru/hako/<tag>` in `flake.lock`, and call `hako.lib.<system>.mkImage`.
