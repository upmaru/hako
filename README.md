# hako

[![Hex.pm](https://img.shields.io/hexpm/v/hako.svg)](https://hex.pm/packages/hako)
[![Docs](https://img.shields.io/badge/hex-docs-blue.svg)](https://hexdocs.pm/hako)
[![CI](https://github.com/upmaru/hako/actions/workflows/ci.yml/badge.svg)](https://github.com/upmaru/hako/actions/workflows/ci.yml)
[![License](https://img.shields.io/hexpm/l/hako.svg)](https://github.com/upmaru/hako/blob/main/LICENSE)

Package Elixir/BEAM Mix releases and self-contained Linux programs into **shell-less, non-root, `glibc` OCI container images** — with no Dockerfile, no Alpine/`musl`, no `/bin/sh`, and no `curl`.

```text
Elixir Mix release (+ Hako.step/1)  ──┐
                                      ├──▶  hako.lib.<system>.mkImage  ──▶  Non-root shell-less glibc OCI image
Linux app / packages (+ hako.json)  ──┘       layered via nix2container       supervised by /bin/hako (PID 1)
```

## Why hako?

- **Enforced shell-less images** — `mkImage` audits both the staged application tree and the full Nix runtime closure (including transitive dependencies and store paths referenced by OCI config) and fails the build with no opt-out if any shell, shell shim, package manager, `curl`, or `musl` library is present.
- **No Alpine / `musl` surprises** — Images use Nix `glibc` (with NSS DNS modules, CA certificates, and `tzdata`), so native NIFs and host libraries (such as NVIDIA/CUDA drivers) work without `musl` incompatibilities or surprise `apk` breakages.
- **Tiny PID 1 supervisor & healthcheck** — `/bin/hako` (~650 KB, linked only against Nix `glibc`) boots `erlexec` or generic `exec` binaries directly via `execve`, runs sequential `pre_start` tasks, reaps zombies (`SIGCHLD`), forwards signals, and provides a built-in HTTP/1.1 `healthcheck` without `curl`.
- **Zero runtime Elixir overhead** — For BEAM apps, `:hako` is a `runtime: false` build-time release step. It never enters your production release's OTP application tree.
- **Shared lower layers, no Docker daemon** — BEAM and `exec` images share identical `glibc`/certs/`tzdata`, `/bin/hako`, and `extraLibs` layers and push directly to any OCI registry via `copyTo`.

---

## Elixir / BEAM Quick Start (3 Steps)

### Step 1: Add `:hako` to `mix.exs`

Add `{:hako, "~> 0.2", runtime: false}` to `deps` and hook `&Hako.step/1` into your release:

```elixir
defmodule MyApp.MixProject do
  use Mix.Project

  def project do
    [
      app: :my_app,
      version: "0.1.0",
      elixir: "~> 1.18",
      deps: deps(),
      releases: releases()
    ]
  end

  defp deps do
    [
      {:hako, "~> 0.2", runtime: false}
    ]
  end

  defp releases do
    [
      my_app: [
        include_executables_for: [],
        steps: [:assemble, &Hako.step/1],
        hako: [
          pre_start: ["MyApp.Release.migrate()"],
          healthcheck: [path: "/health", port: 4000],
          env: %{"PHX_SERVER" => "true"},
          strict_shellless: true
        ]
      ]
    ]
  end
end
```

When you run `MIX_ENV=prod mix release`, Mix assembles your normal OTP release (`.boot`, `sys.config`, `runtime.exs`, `vm.args`, ERTS, consolidated protocols) without shell scripts, and `Hako.step/1` writes `releases/<vsn>/hako.json`.

### Step 2: Add `flake.nix` to build the OCI image

Pin a tagged release of `hako` and pass your assembled Mix release into `hako.lib.<system>.mkImage`:

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.11";
    # Note: upmaru/hako uses SHA-256 Git commits, so pin the release tarball URL
    # (Nix locks its narHash reproducibly in flake.lock).
    hako.url = "https://github.com/upmaru/hako/archive/refs/tags/v0.2.0.tar.gz";
  };

  outputs = { self, nixpkgs, hako }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f {
        inherit system;
        pkgs = import nixpkgs { inherit system; };
      });
    in
    {
      packages = forAllSystems ({ system, pkgs }:
        let
          # Derivation that builds your Linux Mix release (_build/prod/rel/my_app).
          myAppRelease = pkgs.callPackage ./nix/release.nix { };
        in
        {
          image = hako.lib.${system}.mkImage {
            name = "ghcr.io/your-org/my-app";
            tag = "0.1.0";
            release = myAppRelease;
            releaseName = "my_app";
            extraLibs = [
              pkgs.openssl
              # Add any native libraries your NIFs need, e.g. pkgs.libsodium, pkgs.vips
            ];
            ports = [ 4000 ];
          };
        });
    };
}
```

> **Why build the release with Nix Erlang/OTP?**
> `mkImage` ships Nix's `glibc` under `/nix/store` (no `/lib64/ld-linux-*.so.*` FHS loader). Building your Mix release with Nix's Erlang/OTP (`pkgs.beamMinimal27Packages.erlang` and `elixir`, e.g. via `beamPackages.mixRelease` or inside `nix develop`) ensures `erlexec`, `beam.smp`, and any compiled NIFs link directly against that exact Nix `glibc` closure.
> If you pass a local prebuilt Nix-compiled release directory (such as `./_build/prod/rel/my_app`, which is typically `.gitignore`d), invoke Nix with `path:.` (e.g. `nix run path:.#image.copyToDockerDaemon`) so Nix reads untracked build artifacts.

### Step 3: Run, Healthcheck, and Push

**Test locally with Docker (works with a read-only root filesystem):**

```bash
# Load the image into your local Docker daemon
nix run .#image.copyToDockerDaemon

# Run your app (pre_start migrations run automatically before BEAM starts)
docker run --rm \
  --read-only \
  --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  -p 4000:4000 \
  -e DATABASE_URL="ecto://..." \
  -e SECRET_KEY_BASE="..." \
  ghcr.io/your-org/my-app:0.1.0
```

**Run a one-off Elixir task (`eval`) without `/bin/sh`:**

```bash
docker run --rm \
  -e DATABASE_URL="ecto://..." \
  ghcr.io/your-org/my-app:0.1.0 \
  eval "MyApp.Release.seed()"
```

**Healthcheck in Docker Compose or Kubernetes (no `curl` needed):**

```yaml
# Docker Compose
healthcheck:
  test: ["CMD", "/bin/hako", "healthcheck"]
  interval: 10s
  timeout: 3s
  retries: 3
```

```yaml
# Kubernetes livenessProbe / readinessProbe
readinessProbe:
  exec:
    command: ["/bin/hako", "healthcheck"]
  periodSeconds: 10
  timeoutSeconds: 3
```

**Push directly to a registry in CI (no Docker daemon required):**

```bash
# On x86_64-linux runner
nix run .#image.copyTo -- \
  --dest-creds "${REGISTRY_USER}:${REGISTRY_TOKEN}" \
  "docker://ghcr.io/your-org/my-app:0.1.0-amd64"

# On aarch64-linux runner
nix run .#image.copyTo -- \
  --dest-creds "${REGISTRY_USER}:${REGISTRY_TOKEN}" \
  "docker://ghcr.io/your-org/my-app:0.1.0-arm64"

# Publish a multi-arch manifest pointing to both images
docker buildx imagetools create \
  -t ghcr.io/your-org/my-app:0.1.0 \
  ghcr.io/your-org/my-app:0.1.0-amd64 \
  ghcr.io/your-org/my-app:0.1.0-arm64
```

---

## Generic `exec` Runtime (Rust, Go, Zig/C, Static Binaries, Bun, Headless JVM)

When called without `release`, `hako.lib.<system>.mkImage` packages any self-contained Linux program using `app` (copied into `appRoot`, default `/app`) and/or `packages` (layered cleanly with `bin/*` linked into `<appRoot>/bin`), paired with either inline manifest attributes or a checked-in `hako.json`.

### Manifest Format (`hako.json`)

Hako uses a single JSON-only manifest (`schema_version: 1`). Omitting `"runtime"` defaults to `"beam"`; generic programs set `"runtime": "exec"`:

```json
{
  "schema_version": 1,
  "runtime": "exec",
  "command": ["/app/bin/server", "--port", "8080"],
  "workdir": "/app",
  "pre_start": [["/app/bin/migrate", "up"]],
  "healthcheck": {
    "host": "127.0.0.1",
    "port": 8080,
    "path": "/health",
    "timeout_ms": 3000
  },
  "env": {
    "RUST_LOG": "info"
  }
}
```

- All executable paths in `command` and `pre_start` must be **absolute** (no `PATH` lookup, no shell string splitting).
- Unknown fields in `exec` manifests are rejected (so a typo like `"prestart"` fails immediately rather than skipping a migration).
- `"command"` is optional for `hako run`, `hako healthcheck`, and `hako validate`, and required for `hako start`.
- `mkImage` writes the manifest to `<appRoot>/hako.json`, sets `HAKO_CONFIG=<appRoot>/hako.json`, validates it at Nix build time with `/bin/hako validate`, and verifies that every `command[0]` and `pre_start[*][0]` binary exists, is executable, and has its ELF or script interpreter present in the image.

### Packaging with Inline Attributes vs. Checked-in `hako.json`

**Inline attributes** (`command`, `preStart`, `healthcheck`, `manifestEnv` populate `hako.json`; `env` sets OCI `Config.Env`):

```nix
image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/my-service";
  tag = "0.1.0";
  packages = [ myServicePkg ];
  extraLibs = [ pkgs.openssl ];
  preStart = [ [ "/app/bin/migrate" "up" ] ];
  command = [ "/app/bin/server" "--port" "8080" ];
  healthcheck = { path = "/health"; port = 8080; };
  manifestEnv = { RUST_LOG = "info"; };
  ports = [ 8080 ];
};
```

**Checked-in `hako.json`:**

```nix
image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/my-service";
  tag = "0.1.0";
  app = ./dist;
  packages = [ myServicePkg ];
  config = ./hako.json;
  ports = [ 8080 ];
};
```

### Language Examples

**Rust** (built with `pkgs.rustPlatform.buildRustPackage`):

```nix
image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/rust-api";
  packages = [ myRustApp ];
  extraLibs = [ pkgs.openssl ];
  command = [ "/app/bin/rust-api" ];
  healthcheck = { path = "/health"; port = 8080; };
  ports = [ 8080 ];
};
```

**Go** (build with `-trimpath -ldflags="-s -w"` or `pkgs.buildGoModule` so debug info does not retain a Nix store reference to `pkgs.go`, which depends on `bash`):

```nix
myGoApp = pkgs.buildGoModule {
  pname = "go-api";
  version = "0.1.0";
  src = ./.;
  vendorHash = "...";
  env.CGO_ENABLED = 0;
  ldflags = [ "-s" "-w" ];
};

image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/go-api";
  packages = [ myGoApp ];
  command = [ "/app/bin/go-api" ];
  healthcheck = { path = "/health"; port = 8080; };
  ports = [ 8080 ];
};
```

**Zig / C** (compiled against Nix `glibc` or statically linked):

```nix
image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/c-service";
  packages = [ myCService ];
  extraLibs = [ pkgs.libsodium pkgs.openssl ];
  preStart = [ [ "/app/bin/init-step" ] ];
  command = [ "/app/bin/c-service" ];
  healthcheck = { path = "/health"; port = 8080; };
  ports = [ 8080 ];
};
```

**Static Linux Binaries** (built outside Nix or cross-compiled with `CGO_ENABLED=0` / static linking — no dynamic ELF interpreter needed):

```nix
image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/static-app";
  app = ./dist; # contains bin/my-static-server
  command = [ "/app/bin/my-static-server" ];
  healthcheck = { path = "/health"; port = 8080; };
  ports = [ 8080 ];
};
```

**Bun** (`pkgs.bun` — verified on `x86_64-linux` and `aarch64-linux`):

```nix
image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/bun-api";
  app = ./dist; # prebuilt bundle (run `bun build` at build time)
  packages = [ pkgs.bun ];
  command = [ "/app/bin/bun" "/app/server.js" ];
  healthcheck = { path = "/health"; port = 8080; };
  ports = [ 8080 ];
};
```

**Headless JVM** (`pkgs.jre_headless` — verified on `x86_64-linux` and `aarch64-linux`):

```nix
image = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/jvm-api";
  app = ./dist; # prebuilt fat JAR or compiled classes
  packages = [ pkgs.jre_headless ];
  command = [ "/app/bin/java" "-jar" "/app/app.jar" ];
  healthcheck = { path = "/health"; port = 8080; };
  ports = [ 8080 ];
};
```

### Binaries Built Outside Nix

`mkImage` ships Nix `glibc` under `/nix/store`, not `/lib64/ld-linux-x86-64.so.2` or `/lib/ld-linux-aarch64.so.1`. If you pass a dynamically linked binary compiled on Debian, Ubuntu, or another FHS distro, `mkImage`'s build-time runnability check rejects it immediately and names the missing interpreter.

To package non-Nix binaries cleanly:

1. **Compile statically** (for example, `CGO_ENABLED=0` in Go, or a static C/Zig/Rust build), **or**
2. **Build inside Nix** (`buildRustPackage`, `buildGoModule`, `stdenv.mkDerivation`) so the binary links directly against Nix `glibc`, **or**
3. **Patch the ELF interpreter and RPATH** in a Nix derivation using `pkgs.autoPatchelfHook` / `patchelf` against `pkgs.glibc` and your `extraLibs`.

### Validating Config and Running Ad-Hoc Commands

```bash
# Validate a local hako.json in CI before building
hako validate --config ./hako.json

# Supervise an ad-hoc binary directly inside a container (no shell, no manifest required)
docker run --rm --read-only --tmpfs /tmp:rw,nosuid,nodev,mode=1777 \
  ghcr.io/your-org/my-service:0.1.0 \
  run -- /app/bin/worker --concurrency 4
```

---

## Shell-Less Content Check

Every `mkImage` build (both `release` and `exec`) runs a mandatory content check with no opt-out. The build fails if the staged application tree or any Nix store path in the runtime closure (including transitive dependencies of `release`, `app`, `packages`, `extraLibs`, and store paths referenced in `env`, `cmd`, `entrypoint`, or `labels`) contains:

- Shells or shell shims: `sh`, `bash`, `dash`, `ash`, `zsh`, `ksh`, `mksh`, `fish`, `busybox`, `toybox`
- Package managers or `curl`: `apk`, `apt`, `apt-get`, `dpkg`, `curl`, `nix`
- Any `musl` store path or `lib/*musl*` library/loader

When a build is rejected, the diagnostic names both the forbidden file and its Nix store path. Use `nix why-depends` on your input derivation or staged app root to trace why the dependency entered the closure:

```bash
# Example: trace why a bash store path was pulled into an input package or app root
nix why-depends /nix/store/<input-store-path> /nix/store/<hash>-bash-5.3p3
```

Common fixes:
- Pass library packages through `extraLibs` (which automatically selects `lib.getLib`), or pick a library-only output instead of a package's wrapped `bin` output.
- Strip compiler store paths from Go binaries with `-trimpath -ldflags="-s -w"`.
- Replace wrapper scripts that use `#!/bin/sh` or `#!/usr/bin/env bash` with direct binary invocation in `hako.json`.

---

## Shell-Less Coding Guide & Agent Skill

Writing applications for shell-less containers requires avoiding shell-dependent APIs (`System.shell/2`, `:os.cmd/1`, `subprocess.run(..., shell=True)`, `os.system()`, `child_process.exec()`, `npm start`, etc.) and passing explicit argv arrays to absolute paths instead.

- **Per-language guide (single source of truth):** See [Shell-Less Runtime Guide](https://github.com/upmaru/hako/blob/main/skills/hako-shell-less/references/languages.md) (`skills/hako-shell-less/references/languages.md`) for supported runtimes, failure modes (including silent non-raising failures), and argv replacements across Elixir/Erlang, Rust, Go, C/Zig, Bun, JVM, Python, and Node.js.
- **Coding agent skill:** Install [hako-shell-less](https://github.com/upmaru/hako/blob/main/skills/hako-shell-less/SKILL.md) (`skills/hako-shell-less/`) so coding agents avoid shell calls, list external binaries in `packages`, and report shell-dependent third-party libraries instead of adding shells or shims:

```bash
# Copy or symlink the skill into your project's or home agent skills directory
mkdir -p .agents/skills
cp -R path/to/hako/skills/hako-shell-less .agents/skills/hako-shell-less
```

---

## Common Patterns

### Phoenix + Ecto Migrations

Keep your standard `MyApp.Release` module (the same one generated by `mix phx.gen.release`):

```elixir
defmodule MyApp.Release do
  @app :my_app

  def migrate do
    Application.load(@app)

    for repo <- Application.fetch_env!(@app, :ecto_repos) do
      {:ok, _, _} = Ecto.Migrator.with_repo(repo, &Ecto.Migrator.run(&1, :up, all: true))
    end
  end
end
```

Configure `pre_start: ["MyApp.Release.migrate()"]` in `mix.exs`. On container startup, `/bin/hako start` runs `MyApp.Release.migrate()` with `config/runtime.exs` loaded (`DATABASE_URL`, secrets, etc.). If migrations fail, `/bin/hako` exits immediately with the non-zero status code without starting the server.

### Image Variants Sharing Cached Layers

Need a staging or CI image with extra startup tasks? Override `cmd` in `mkImage` — all lower layers (`glibc`, certs, `/bin/hako`, `extraLibs`, and your app) stay 100% cache-identical:

```nix
image-ci = hako.lib.${system}.mkImage {
  name = "ghcr.io/your-org/my-app";
  tag = "ci";
  release = myAppRelease;
  releaseName = "my_app";
  extraLibs = [ pkgs.openssl ];
  cmd = [ "start" "--append-pre-start" "MyApp.Release.seed()" ];
};
```

---

## Configuration Reference

### `mix.exs` (`hako:` release options)

| Option | Type | Default | Description |
| --- | --- | --- | --- |
| `pre_start` | `[String.t()]` | `[]` | Ordered Elixir expressions run sequentially via `start_clean` + `config/runtime.exs` before booting the server. Non-zero exit or `SIGTERM` aborts startup. |
| `healthcheck` | Keyword / Map | `[host: "127.0.0.1", port: 4000, path: "/", timeout_ms: 3000]` | Default HTTP/1.1 `GET` probe target for `/bin/hako healthcheck`. |
| `env` | `%{String.t() => String.t()}` | `%{}` | Default environment variables applied when unset in the container environment. |
| `strict_shellless` | `boolean()` | `false` | Fail `mix release` if `include_executables_for` is non-empty. |
| `strip_executables` | `boolean()` | `false` | Remove generated `bin/<app>` scripts when `include_executables_for` is non-empty. |

### `hako.lib.<system>.mkImage` Options

| Option | Mode | Default | Description |
| --- | --- | --- | --- |
| `name` | Both | *(required)* | OCI image name (e.g. `"ghcr.io/your-org/my-app"`). |
| `tag` | Both | `"latest"` | OCI image tag. |
| `release` | BEAM | `null` | Path or derivation containing the assembled Mix release (selects BEAM mode). |
| `releaseName` | BEAM | `null` | Sets `RELEASE_NAME` (when omitted, `/bin/hako` reads `hako.json`). |
| `releaseRoot` | BEAM | `"/app"` | Container path where the Mix release is copied. |
| `releaseTmp` | BEAM | `"/tmp/<releaseName>"` | Writable temp directory for `RELEASE_TMP`. |
| `stripReleaseShellScripts` | BEAM | `true` | Removes unused POSIX shell wrappers inside `erts-*/bin`. |
| `app` | `exec` | `null` | Directory copied into `appRoot`. |
| `packages` | `exec` | `[]` | Nix derivations layered cleanly whose `bin/*` entries are linked into `<appRoot>/bin`. |
| `appRoot` | `exec` | `"/app"` | Container path where `app`, linked `bin/*`, and `hako.json` are placed. |
| `config` | `exec` | `null` | Path to a checked-in `hako.json` file (mutually exclusive with inline manifest attributes). |
| `command` | `exec` | `null` | Inline `hako.json` `command` argv list (absolute executable path first). |
| `preStart` | `exec` | `null` | Inline `hako.json` `pre_start` list of argv lists. |
| `healthcheck` | `exec` | `null` | Inline `hako.json` `healthcheck` attrset (`host`, `port`, `path`, `timeout_ms`). |
| `manifestEnv` | `exec` | `null` | Inline `hako.json` `env` defaults attrset (applied only when unset at runtime). |
| `extraLibs` | Both | `[]` | Extra Nix library packages (e.g. `[ pkgs.libsodium pkgs.openssl ]`) layered cleanly and added to `LD_LIBRARY_PATH`. |
| `entrypoint` | Both | `[ "/bin/hako" ]` | OCI `Entrypoint`. |
| `cmd` | Both | `[ "start" ]` | OCI `Cmd`. |
| `ports` | Both | `[ 4000 ]` (BEAM) / `[]` (`exec`) | List of TCP port numbers exposed in OCI `ExposedPorts`. |
| `exposedPorts` | Both | `null` | Explicit OCI `ExposedPorts` attrset (overrides `ports` when set). |
| `env` | Both | `[]` | OCI `Config.Env` entries as an attrset `{ KEY = "VAL"; }` or list `[ "KEY=VAL" ]`. |
| `user` / `group` | Both | `"app"` / `"app"` | Non-root user/group names written to `/etc/passwd` and `/etc/group`. |
| `uid` / `gid` | Both | `1001` / `1001` | Non-root numeric UID/GID (must be non-zero). |
| `workingDir` | Both | `releaseRoot` / `appRoot` | OCI `WorkingDir`. |
| `labels` | Both | `{}` | Optional OCI `Labels` attrset. |
| `maxLayers` | Both | `100` | Maximum OCI layer count passed to `nix2container`. |

### `/bin/hako` CLI Reference

```text
hako [--config <PATH>] [--release-root <PATH>] start [--pre-start <EXPR>]... [--append-pre-start <EXPR>]... [--skip-pre-start]
hako [--config <PATH>] run [--workdir <DIR>] -- <BIN> [ARGS...]
hako [--config <PATH>] [--release-root <PATH>] eval <EXPR> [-- <ARGS>...]
hako [--config <PATH>] [--release-root <PATH>] healthcheck [--host <HOST>] [--port <PORT>] [--path <PATH>] [--timeout-ms <MS>]
hako [--config <PATH>] [--release-root <PATH>] validate
hako --version | --help
```

- **Manifest discovery order:** `--config <PATH>` → `HAKO_CONFIG` → explicit `--release-root`/`RELEASE_ROOT` (`releases/<vsn>/hako.json` only) → auto-detected Mix release (`releases/start_erl.data`) in cwd or `/app` → `./hako.json` → `/app/hako.json`.
- **`start`**: Runs `pre_start` tasks sequentially, then supervises either BEAM (`erts-*/bin/erlexec`, forwarding `SIGTERM`/`SIGINT`) or an `exec` `command` (forwarding `SIGTERM`/`SIGINT`/`SIGQUIT` plus `SIGHUP`/`SIGUSR1`/`SIGUSR2` to the primary process) with PID 1 zombie reaping (`SIGCHLD`). `--skip-pre-start` works in both modes; `--pre-start` and `--append-pre-start` are BEAM-only.
- **`run`**: Directly executes `<BIN> [ARGS...]` (absolute path, no shell splitting) under PID 1 supervision without requiring a Mix release or `hako.json`. Applies manifest `env` defaults and `workdir` (overridden by `--workdir`) when a manifest is discovered or selected.
- **`eval <EXPR>`**: BEAM-only. Runs a single Elixir expression via `start_clean` with `config/runtime.exs` loaded and exits with BEAM's status code.
- **`healthcheck`**: Issues a bounded-timeout HTTP/1.1 `GET` over TCP (including bounded DNS lookup) for either BEAM or `exec` images. Exits `0` for HTTP 2xx/3xx and non-zero for 4xx/5xx, timeouts, or connection errors.
  - Precedence: CLI flags → container env (`HAKO_HEALTHCHECK_*`, `PORT`) → manifest `env` → manifest `healthcheck` → built-in defaults (`127.0.0.1:4000/`, `3000ms`).
- **`validate`**: Discovers or loads `hako.json`, validates schema and fields, and exits `0` on valid config or non-zero with a stderr diagnostic on any error.

---

## Development & Verification

```bash
# Elixir package tests, formatting, docs, and Hex build
mix format --check-formatted
mix test
mix hex.build
mix docs --warnings-as-errors

# Rust PID 1 launcher unit + exec + real Elixir Mix release integration tests
HAKO_REQUIRE_MIX_TESTS=1 cargo test --manifest-path launcher/Cargo.toml

# Nix flake checks (glibc-only ldd check, BEAM & exec audits, expected-failure content & runnability checks)
nix flake check path:. -L

# Live OCI container integration tests (BEAM + generic exec)
nix run path:.#fixture-image.copyToDockerDaemon
./test/container_integration.sh hako-fixture:test

nix run path:.#fixture-exec-image.copyToDockerDaemon
./test/container_exec_integration.sh hako-fixture-exec:test
```
