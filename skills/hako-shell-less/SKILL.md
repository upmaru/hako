---
name: hako-shell-less
description: Guide for writing, reviewing, and packaging application code that runs inside shell-less `hako` OCI images (no `/bin/sh`, no shell shims, no `curl`, no package managers). Use whenever writing subprocess calls, container entrypoints, pre-start tasks, or `hako` `mkImage` / `hako.json` configurations, or when diagnosing missing-shell errors or `mkImage` content-check rejections.
---

# Writing Shell-Less Code for `hako` Images

`hako` runtime images are non-root, `glibc`-based, and **strictly shell-less**: they contain no `/bin/sh`, `bash`, `dash`, `ash`, `busybox`, shell shim, package manager (`apk`, `apt`, `dpkg`, `nix`), `curl`, or `musl` — including anywhere under `/nix/store`. `lib.<system>.mkImage` enforces this on every build with no opt-out.

## Hard Rules (Never Violate)

1. **No shells:** Never add `/bin/sh`, `bash`, `busybox`, `toybox`, or any other shell to `packages`, `extraLibs`, or `app`.
2. **No shell shims:** Never create a `bin/sh` wrapper, symlink `/bin/sh` to `/bin/hako` or another binary, or build a `sh -c` emulator.
3. **No bypasses:** Never try to disable, patch around, or circumvent `mkImage`'s content check.
4. **Report shell-dependent third-party libraries:** If a required dependency invokes `/bin/sh` at runtime (or its Nix package pulls `bash` into the runtime closure), **stop and report that dependency to the user**. Propose a shell-free alternative library, a library-only output / bash-free override, or a different non-Hako base image — do not add a shell or shim.

## Workflow When Writing, Reviewing, or Packaging Code for `hako`

1. **Replace every shell invocation with direct argv execution.**
   - Pass explicit argv arrays directly to executables — never construct a shell command string, never set `shell=True` / `shell: true`, and never invoke `/bin/sh -c`.
   - Always use **absolute executable paths** (for example `/app/bin/convert` or `/app/bin/migrate`) because `hako` images do not rely on `PATH` lookup.
   - Consult [references/languages.md](references/languages.md) for language-specific shell-dependent APIs, silent failures (such as Python `os.system()`, Erlang `:os.cmd/1`, and C `system()`), current `mkImage` runtime support, and exact argv replacements.

2. **Ship external binaries properly for your `mkImage` mode.**
   - **For `exec` images (`app` / `packages`):** Declare any external CLI program your application spawns at runtime (e.g., `ffmpeg`, `imagemagick`, `pdftoppm`, database migration tools) in `mkImage { packages = [ ... ]; }` so its `bin/*` entries are linked into `<appRoot>/bin/<name>` and audited by the content check.
   - **For BEAM images (`release = ...`):** `mkImage` rejects combining `release` with `packages`. Pass native shared libraries (for NIFs) via `extraLibs`, and include any required standalone CLI binaries inside your release tree (for example, copying them into `$out/bin/` or `priv/` in your Mix release Nix derivation) or its runtime closure so they ship with the release and are audited by the same shell-less content check.
   - If adding a tool or dependency triggers `mkImage`'s content check (for example, because a Nix wrapper script references `bash`), trace it with `nix why-depends <input-store-path> <forbidden-store-path>` and check whether a library output, a bash-free alternative, or a custom derivation without shell wrappers exists. If not, report the blocker to the user.

3. **Run package-manager and build scripts at build time, never at container startup.**
   - Never use `npm start`, `pnpm start`, `yarn start`, `bun run start`, `poetry run`, `uv run`, `./gradlew`, or `bin/<app>` shell wrappers as `command` or `pre_start` in `hako.json`.
   - Compile assets, transpile code, and install dependencies during the Nix/CI build step, then point `hako.json`'s `command` and `pre_start` directly at the final binary or runtime entrypoint as absolute argv arrays.

4. **Audit dependencies as well as first-party code.**
   - Search application code **and** third-party libraries for shell helpers (`System.shell`, `:os.cmd`, `subprocess` with `shell=True`, `os.system`, `os.popen`, `child_process.exec`, `shell: true`, `Runtime.exec(String)`, `/bin/sh`, `sh -c`, `system(`, `popen(`).
   - For Elixir releases, keep `include_executables_for: []` and `strict_shellless: true` in `mix.exs`.
   - For `exec` images, validate `hako.json` with `/bin/hako validate` and test inside a read-only container (`docker run --read-only --tmpfs /tmp:rw,nosuid,nodev,mode=1777 ...`).

## Language Reference

See [references/languages.md](references/languages.md) for the complete per-language table covering Elixir/Erlang, Rust, Go, C/Zig, Bun, JVM, Python, and Node.js, including which runtimes `mkImage` currently supports.
