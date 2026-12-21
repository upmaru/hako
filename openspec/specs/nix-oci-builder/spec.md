# nix-oci-builder Specification

## Purpose

Provide a reusable Nix Flake OCI image builder (`mkImage`) that packages any Elixir Mix release and `/bin/hako` into a minimal, non-root, shell-less `glibc` container image for `x86_64-linux` and `aarch64-linux` without Alpine or `musl`.

## Requirements

### Requirement: Shell-less `glibc` layered OCI image assembly

`lib.<system>.mkImage` SHALL produce a layered OCI image via `nix2container` for `x86_64-linux` and `aarch64-linux` containing the Mix release, `/bin/hako`, Nix `glibc` (with NSS DNS modules) and runtime libraries required by BEAM and caller-supplied `extraLibs`, CA certificates (`SSL_CERT_FILE`), timezone data (`TZDIR`), `/etc/passwd`, `/etc/group`, `/etc/nsswitch.conf`, and writable `/tmp` and `RELEASE_TMP`. The image SHALL NOT include `/bin/sh`, `apk`, `apt`, `curl`, `musl`, or `nix`.

#### Scenario: Build a shell-less `glibc` image with native libraries

- **WHEN** a consuming flake calls `mkImage` with a compiled Mix release and `extraLibs = [ pkgs.libsodium pkgs.openssl ]`
- **THEN** the resulting OCI image runs the app as a non-root user with working DNS, TLS CA certificates, and NIF shared libraries, and attempting to execute `/bin/sh` inside the container fails

#### Scenario: Layer separation keeps base runtime cacheable

- **WHEN** the application release changes without changing `glibc`, `extraLibs`, or `/bin/hako`
- **THEN** lower runtime layers remain unchanged and only the upper application layer changes

### Requirement: Configurable entrypoint, command overrides, and environment

`mkImage` SHALL configure the OCI `Entrypoint` to `["/bin/hako"]` with default `Cmd` `["start"]` (or caller-provided overrides such as extra `--pre-start` arguments), exposed ports, `WorkingDir`, non-root `User` (`uid:gid`), and caller-supplied environment variables while setting defaults for `RELEASE_ROOT`, `RELEASE_NAME`, `RELEASE_TMP`, `SSL_CERT_FILE`, and `TZDIR`.

#### Scenario: Rely on `hako.json` defaults or override via `mkImage`

- **WHEN** a caller builds a production image using `hako.json` defaults and a CI variant overriding `cmd` with an additional `--pre-start` expression
- **THEN** both images share the same lower runtime layers while executing their respective boot steps through `/bin/hako`

### Requirement: Daemonless registry push and multi-arch flake distribution

Images built by `mkImage` SHALL expose `nix2container`’s `copyTo` / `copyToRegistry` outputs so CI can push images directly to OCI registries without a Docker daemon. The `hako` flake SHALL expose `packages.<system>.launcher` for both `x86_64-linux` and `aarch64-linux` so consumers can pin a Git tag in `flake.lock` and fetch prebuilt `/bin/hako` binaries from a Nix binary cache.

#### Scenario: Pin and consume `hako` from an external repository

- **WHEN** an application flake pins `github:upmaru/hako/<tag>` and builds its image on `x86_64-linux` or `aarch64-linux`
- **THEN** Nix resolves `/bin/hako` and `mkImage` reproducibly from `flake.lock` and produces an OCI image pushable via `copyTo` without requiring a local Docker daemon
