# nix-oci-builder Specification

## Purpose

Provide a reusable Nix Flake OCI image builder (`mkImage`) that packages any Elixir Mix release or self-contained Linux program (`exec`), together with `/bin/hako`, into a minimal, non-root, shell-less `glibc` container image for `x86_64-linux` and `aarch64-linux` without Alpine or `musl`, failing the build if the image would contain a shell, shell shim, package manager, or `curl`.

## Requirements

### Requirement: Shell-less `glibc` layered OCI image assembly

`lib.<system>.mkImage` SHALL produce a layered OCI image via `nix2container` for `x86_64-linux` and `aarch64-linux` containing the Mix release or `exec` application, `/bin/hako`, Nix `glibc` (with NSS DNS modules), the shared runtime libraries, caller-supplied `extraLibs`, CA certificates (`SSL_CERT_FILE`), timezone data (`TZDIR`), `/etc/passwd`, `/etc/group`, `/etc/nsswitch.conf`, and writable `/tmp` (plus `RELEASE_TMP` for BEAM images). The image SHALL NOT include a shell, a shell substitute or shim, `apk`, `apt`, `curl`, `musl`, or `nix` at any path, including under `/nix/store`.

#### Scenario: Build a shell-less `glibc` image with native libraries

- **WHEN** a consuming flake calls `mkImage` with a compiled Mix release and `extraLibs = [ pkgs.libsodium pkgs.openssl ]`
- **THEN** the resulting OCI image runs the app as a non-root user with working DNS, TLS CA certificates, and NIF shared libraries, and attempting to execute `/bin/sh` inside the container fails

#### Scenario: Layer separation keeps base runtime cacheable

- **WHEN** the Mix release or `exec` application changes without changing `glibc`, `extraLibs`, or `/bin/hako`
- **THEN** lower runtime layers remain unchanged and only the upper application layer changes

### Requirement: Configurable entrypoint, command overrides, and environment

`mkImage` SHALL configure the OCI `Entrypoint` to `["/bin/hako"]` with default `Cmd` `["start"]` (or caller-provided overrides, such as extra `--pre-start` arguments for BEAM images), exposed ports, `WorkingDir`, non-root `User` (`uid:gid`), and caller-supplied environment variables while setting defaults for `SSL_CERT_FILE` and `TZDIR`, plus `RELEASE_ROOT`, `RELEASE_NAME`, and `RELEASE_TMP` for BEAM `release` images or `HAKO_CONFIG` for `exec` images.

#### Scenario: Rely on `hako.json` defaults or override via `mkImage`

- **WHEN** a caller builds a production BEAM image using `hako.json` defaults and a CI variant overriding `cmd` with an additional `--pre-start` expression
- **THEN** both images share the same lower runtime layers while executing their respective boot steps through `/bin/hako`

### Requirement: Daemonless registry push and multi-arch flake distribution

Images built by `mkImage` SHALL expose `nix2container`’s `copyTo` / `copyToRegistry` outputs so CI can push images directly to OCI registries without a Docker daemon. The `hako` flake SHALL expose `packages.<system>.launcher` for both `x86_64-linux` and `aarch64-linux` so consumers can pin a Git tag in `flake.lock` and fetch prebuilt `/bin/hako` binaries from a Nix binary cache.

#### Scenario: Pin and consume `hako` from an external repository

- **WHEN** an application flake pins `github:upmaru/hako/<tag>` and builds its image on `x86_64-linux` or `aarch64-linux`
- **THEN** Nix resolves `/bin/hako` and `mkImage` reproducibly from `flake.lock` and produces an OCI image pushable via `copyTo` without requiring a local Docker daemon

### Requirement: `mkImage` fails the build when an image would contain a shell

`mkImage` SHALL inspect every file tree and Nix store path the image would ship, including transitive dependencies of `release`, `app`, `packages`, and `extraLibs` and store paths referenced by image configuration, and SHALL fail the Nix build if any contains an executable shell, shell substitute, package manager, `curl`, or `musl` library/loader. The check SHALL apply to both `release` and `exec` images, SHALL cover `/nix/store` as well as `/bin` and `lib/`, and SHALL NOT have an option to disable it. The diagnostic SHALL name the forbidden file and the store path containing it.

#### Scenario: Runtime whose dependencies include bash is rejected

- **WHEN** a caller builds an `exec` image with a package whose runtime closure contains `bash`, such as the nixpkgs 25.11 `python3` or `nodejs` package
- **THEN** the Nix build fails with a diagnostic naming the `bash` store path, and no image is produced

#### Scenario: Shell or shim copied with the application is rejected

- **WHEN** `app` contains an executable or symlink `bin/busybox` or `bin/sh`, whatever it contains or points to
- **THEN** the Nix build fails with a diagnostic naming that file

#### Scenario: Existing shell-less BEAM image is unaffected

- **WHEN** a Mix release image whose contents include no forbidden executable is built
- **THEN** the build succeeds with the same image configuration and layer digests as without the check

### Requirement: Generic shell-less program OCI image assembly in `mkImage`

`lib.<system>.mkImage` SHALL support packaging non-Elixir programs when called without `release` by accepting `app` (root directory copied into `appRoot`, default `/app`) and/or `packages` (Nix derivations whose store closures are layered cleanly and whose `bin/*` entries are linked into `<appRoot>/bin`) together with either a checked-in `config` (`hako.json` file path) or inline Nix attributes (`command`, `preStart`, `healthcheck`, `manifestEnv`). `env` SHALL keep setting the OCI container `Config.Env`, and the existing `workingDir` SHALL set the working directory, defaulting to `appRoot`.

`mkImage` SHALL write the manifest to `<appRoot>/hako.json`, set `HAKO_CONFIG` to that path, validate it at Nix build time via `/bin/hako validate`, and reuse the exact same lower `glibc`/certs/`tzdata`/`/bin/hako`/`extraLibs` layers as BEAM images. It SHALL fail when `release` is combined with `exec` inputs, when `config` is combined with inline manifest attributes, when two inputs provide the same `<appRoot>` path, or when `cmd` invokes `start` and the manifest has no `command`. `ports` SHALL default to no exposed ports for `exec` images and remain `[ 4000 ]` for BEAM images.

#### Scenario: Build a shell-less `glibc` image for a non-Elixir binary using inline Nix attributes

- **WHEN** a consuming flake calls `mkImage` with `packages = [ myRustBin ];`, `command = [ "${myRustBin}/bin/server" ];`, `preStart = [ [ "${myRustBin}/bin/migrate" ] ];`, and `healthcheck = { path = "/health"; port = 8080; };`
- **THEN** `mkImage` generates `/app/hako.json`, validates it with `/bin/hako validate` during the Nix build, and produces a non-root shell-less OCI image with zero `/bin/sh`, `apk`, `apt`, `curl`, `musl`, or `nix` files

#### Scenario: Build a shell-less image using a checked-in `hako.json`

- **WHEN** a consuming flake calls `mkImage` with `app = ./dist;` and `config = ./hako.json;`
- **THEN** `mkImage` copies `hako.json` into `/app/hako.json`, validates it at build time, and rejects malformed manifests before image output

#### Scenario: Custom application root and working directory still find the manifest

- **WHEN** an `exec` image is built with `appRoot = "/srv/app"` and `workingDir = "/srv/app/data"`
- **THEN** `/bin/hako start` and `/bin/hako healthcheck` load `/srv/app/hako.json` without extra flags

#### Scenario: BEAM and generic `exec` images share identical lower runtime layers

- **WHEN** an Elixir `release` image and a generic `exec` image are built with the same `extraLibs` on the same `<system>`
- **THEN** the base runtime layer (`glibc`, certs, `tzdata`, rootfs) and `/bin/hako` launcher layer share identical OCI layer digests

### Requirement: `exec` programs are checked for runnability at build time

For `exec` images, `mkImage` SHALL check the executable named first in `command` and in each `pre_start` entry. The build SHALL fail if the file is absent from the image, is not executable, or needs an ELF interpreter or script interpreter that the image does not contain.

#### Scenario: Binary built for a conventional Linux distribution is rejected

- **WHEN** `app` contains a `glibc` binary whose ELF interpreter is `/lib64/ld-linux-x86-64.so.2` and `command` names it
- **THEN** the Nix build fails with a diagnostic naming the binary and the missing interpreter

#### Scenario: Statically linked binary is accepted

- **WHEN** `app` contains a statically linked executable for the target architecture and `command` names it
- **THEN** the interpreter check passes
