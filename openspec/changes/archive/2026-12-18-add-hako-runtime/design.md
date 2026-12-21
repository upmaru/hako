# Design

## Context

See `proposal.md` for motivation and scope. Standard Elixir `mix release` output generates POSIX shell scripts (`bin/<app>`, `erts-*/bin/erl`) that set release environment variables and invoke `erts-*/bin/erlexec`, while Elixir already supports `include_executables_for: []` and custom `steps:` functions to disable shell wrapper generation and augment the assembled release. Removing Alpine (`musl`), `/bin/sh`, `apk`, and `curl` while keeping `glibc` compatibility for host GPU drivers and native libraries is achieved by pairing three minimal, composable pieces in one repository:

1. **`:hako` Hex package (`runtime: false`)** — hooks into `mix release` and writes `releases/<vsn>/hako.json`.
2. **`/bin/hako` Rust PID 1 launcher** — linked dynamically against Nix `glibc`, reads `hako.json`, supervises BEAM via `erlexec`, and runs pre-start tasks and HTTP healthchecks.
3. **`lib.<system>.mkImage` Nix flake helper** — uses `nix2container` to assemble layered, shell-less `glibc` OCI images for `x86_64-linux` and `aarch64-linux`.

## Goals / Non-Goals

**Goals:**
- Keep `mix release` responsible for OTP `.boot` files, protocol consolidation, ERTS bundling, and `config/runtime.exs` (`Config.Provider`) while eliminating all generated shell scripts via `include_executables_for: []`.
- Use a small, explicit JSON manifest (`releases/<vsn>/hako.json`) as the clean contract between `mix.exs` (`Hako.step/1`) and `/bin/hako`.
- Dynamically link `/bin/hako` against Nix’s `glibc` (already present in every BEAM closure) with zero `musl` dependencies.
- Export `packages.<system>.launcher` and `lib.<system>.mkImage` for `x86_64-linux` and `aarch64-linux`, pushable directly to OCI registries without a Docker daemon.

**Non-Goals:**
- Replacing Mix’s OTP release assembler or implementing a self-extracting CLI packager (Burrito).
- Assembling OCI images in pure Elixir without Nix (Nix is what provides reproducible `glibc`, `libsodium`, `openssl`, `cacert`, and `tzdata` closures).
- Static `musl` compilation or supporting non-Linux container runtimes.

## Decisions

### 1. Thin Hex package (`:hako`, `runtime: false`) + `releases/<vsn>/hako.json`
- **Choice:** Ship `mix.exs` and `lib/hako.ex` at the root of `upmaru/hako` as Hex package `:hako` (used with `runtime: false`). Consumers configure:
  ```elixir
  releases: [
    my_app: [
      include_executables_for: [],
      steps: [:assemble, &Hako.step/1],
      hako: [
        pre_start: ["MyApp.Release.migrate()"],
        healthcheck: [path: "/", port: 4000, timeout_ms: 3000]
      ]
    ]
  ]
  ```
- `Hako.step/1` validates options at release build time and writes `releases/<vsn>/hako.json`:
  ```json
  {
    "schema_version": 1,
    "release_name": "my_app",
    "release_vsn": "0.1.0",
    "erts_vsn": "15.2.7",
    "pre_start": ["MyApp.Release.migrate()"],
    "healthcheck": { "host": "127.0.0.1", "port": 4000, "path": "/", "timeout_ms": 3000 },
    "env": {}
  }
  ```
- **Why:** Keeps application lifecycle intent (`pre_start`, `healthcheck`) right next to the Mix release definition in `mix.exs` instead of duplicating flags in Nix or Dockerfiles, adds zero runtime BEAM overhead (`runtime: false`), and keeps `/bin/hako` usable even without `hako.json` via CLI flags.

### 2. Rust dynamically linked against Nix `glibc` for `/bin/hako`
- **Choice:** Implement `launcher/` in Rust (`std` + minimal `libc` FFI for `sigaction`, `waitpid`, `kill`), built via `pkgs.rustPlatform.buildRustPackage` against Nix’s standard `glibc` (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`).
- **Why:**
  - `glibc` is already in every BEAM image closure (required by ERTS, NIFs, and NVIDIA/CUDA host drivers); dynamically linking `/bin/hako` against that exact Nix `glibc` adds zero extra libc overhead (~300–600 KB binary) and avoids `musl` incompatibilities.
  - Stable Rust 1.x avoids pre-1.0 stdlib churn when bumping `nixpkgs` in a shared infrastructure flake.
  - `std::net::TcpStream` gives a zero-extra-crate HTTP/1.1 `healthcheck` subcommand with bounded connect/read/write timeouts.

### 3. Direct `erlexec` boot parity with `mix release`
- **Choice:** Read `releases/start_erl.data` (`<ERTS_VSN> <REL_VSN>`) and optional `releases/<REL_VSN>/hako.json` under `RELEASE_ROOT`:
  - Configure `ROOTDIR`, `BINDIR`, `EMU`, `PROGNAME`, `RELEASE_ROOT`, `RELEASE_NAME`, `RELEASE_VSN`, `RELEASE_TMP` (default `/tmp/<release_name>`), and `RELEASE_BOOT_SCRIPT`.
  - In `start` mode, run configured `pre_start` expressions sequentially first (each via `erlexec` with `start_clean` + `Config.Provider` so `config/runtime.exs` loads `DATABASE_URL` and secrets), aborting on any non-zero exit. Then spawn `erlexec` for the main release (`-boot <REL_DIR>/start`, `-boot_var RELEASE_LIB <RELEASE_ROOT>/lib`, `-args_file <REL_DIR>/vm.args`, `-config <REL_DIR>/sys`, plus Elixir 1.15+ `Config.Provider` flags verified against a real Elixir 1.19 fixture release).
  - Remain PID 1 while supervising BEAM: reap zombies (`waitpid(-1, ...)`) and forward `SIGTERM`/`SIGINT` to the BEAM child PID, propagating BEAM’s exit code on termination.
- **Why:** Matches standard `mix release` boot and `runtime.exs` semantics with zero `/bin/sh`, while keeping read-only rootfs compatibility (`RELEASE_TMP` under `/tmp`).

### 4. `nix2container` layered OCI assembly (`lib/mk-image.nix`)
- **Choice:** Export `lib.<system>.mkImage` using `nix2container`:
  - **Lower cached layers:** `glibc` (with NSS DNS libraries `libnss_dns.so.2`, `libresolv.so.2`), `cacert`, `tzdata`, `/bin/hako`, and caller-supplied `extraLibs` (`libsodium`, `openssl`, `libstdc++`, `ncurses`, etc.).
  - **Minimal rootfs layer:** `/etc/passwd`, `/etc/group`, `/etc/nsswitch.conf`, `/etc/ssl/certs/ca-certificates.crt`, `/tmp` (`01777`), `/var/tmp`, and `/app` owned by the configured non-root UID/GID (`1001:1001`).
  - **Top layer:** Consumer’s assembled Mix release copied to `/app`, exposing `copyTo` / `copyToRegistry` for daemonless `skopeo` pushes.
- **Why:** Keeps base runtime layers stable across app deploys, ensures `glibc` DNS and TLS work cleanly out of the box, and avoids Docker daemon requirements in CI.

### 5. Dual shipping: Hex workload identity (`release.yml`) + Git flake tags
- **Choice:** Publish `:hako` to Hex.pm using Upmaru’s organization-wide Hex workload identity convention (matching `upmaru/opsmaru-incus`):
  - `.github/workflows/release.yml` runs on pushes to `main` and publishes only when the push is the merge commit of one `release/<version>` PR matching `@version` in `mix.exs` and a dated `## <version> — YYYY-MM-DD` section in `CHANGELOG.md` (`.github/scripts/release-merge.sh`).
  - The `hex` job runs in the `release` GitHub Actions environment (deployment branch policy restricted to `main` only) with `id-token: write` and `contents: write`, zero stored `HEX_API_KEY`, and Hex 2.7+ `mix hex.publish --yes --wait` staged approval.
  - Only after Hex serves both the package and docs (`.github/scripts/wait-for-hex-release.sh`) does `.github/scripts/release-tag.sh` create the lightweight `v<version>` tag at the merge commit and create the GitHub Release — giving Nix flake consumers (`github:upmaru/hako/v<version>`) and Hex consumers (`{:hako, "~> <version>", runtime: false}`) one synchronized version tag.
  - CI runs on native `ubuntu-24.04` (`x86_64-linux`) and `ubuntu-24.04-arm` (`aarch64-linux`) runners and caches `packages.<system>.launcher` in a Nix binary cache (Cachix/Attic) so consuming apps fetch prebuilt `/bin/hako` binaries in seconds.

## Risks / Trade-offs

- **[Elixir release boot-flag drift across Elixir minor versions]** → Verify `erlexec` + `Config.Provider` (`runtime.exs`) flags directly against a real Elixir 1.19 fixture Mix release in `checks` so upstream release-format changes fail CI immediately.
- **[`glibc` DNS / `dlopen` surprises in minimal OCI images]** → Bundle `/etc/nsswitch.conf`, `glibc` NSS libs, `cacert`, and `tzdata` explicitly and test DNS, HTTPS, and native shared-library loading inside the built container.
- **[Version skew between Hex `:hako` manifest and `/bin/hako` binary]** → Include `"schema_version": 1` in `hako.json` and fail closed with a clear version-mismatch diagnostic if `/bin/hako` encounters an unsupported schema version.
