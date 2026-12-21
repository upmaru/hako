# Shell-Less Runtime Guide

`hako` runtime OCI images contain **no shell** (`/bin/sh`, `bash`, `dash`, `ash`, `busybox`, etc.), no shell shim, no package managers (`apk`, `apt`, `dpkg`, `nix`), no `curl`, and no `musl` — including under `/nix/store`. `mkImage` enforces this on every build with no opt-out.

This document is the single reference for which language APIs and startup patterns require a shell, how they fail in a `hako` image (including silent failures that do **not** raise an exception), and what argv-based replacements to use instead.

## Current `mkImage` Runtime Support

Runtime packaging support in `mkImage` is tracked separately from the per-language guidance below. Including language guidance for Python or Node.js does **not** mean their nixpkgs 25.11 packages can currently be packaged with `mkImage`.

| Runtime | `mkImage` Packaging Status (nixpkgs 25.11) | Container Verification |
| --- | --- | --- |
| **Elixir / Erlang (BEAM)** | Supported (`release = ...`) | Verified on `x86_64-linux` and `aarch64-linux` |
| **Rust** | Supported (`exec` mode) | Verified in shell-less container |
| **Go** | Supported (`exec` mode; build with `-trimpath -ldflags="-s -w"`) | Verified in shell-less container |
| **C / Zig / Static ELF** | Supported (`exec` mode) | Verified on `x86_64-linux` and `aarch64-linux` |
| **Bun** (`pkgs.bun` 1.3.3) | Supported (`exec` mode) | Verified on `x86_64-linux` and `aarch64-linux` |
| **Headless JVM** (`pkgs.jre_headless` 21) | Supported (`exec` mode) | Verified on `x86_64-linux` and `aarch64-linux` |
| **Python** (`pkgs.python3`) | **Not yet packageable** (nixpkgs `python3` runtime closure includes `bash`, so `mkImage` rejects it) | Not yet verified in a `hako` image |
| **Node.js** (`pkgs.nodejs`) | **Not yet packageable** (nixpkgs `nodejs` runtime closure includes `bash`, so `mkImage` rejects it) | Not yet verified in a `hako` image |

---

## General Rules Across All Languages

1. **Always pass an explicit argv array with an absolute executable path** (e.g., `["/app/bin/convert", input, output]`). `hako` images do not rely on `PATH` lookup or `/bin/sh` parsing.
2. **Ship external CLI tools according to image mode:** for `exec` images, add them to `mkImage`'s `packages` so their binaries are linked into `<appRoot>/bin/<name>`; for BEAM (`release`) images, `mkImage` forbids combining `release` with `packages`, so include required CLI binaries inside your release tree (e.g., `$out/bin/<name>` in your release derivation) or its runtime dependencies and pass shared libraries via `extraLibs`. Both modes are audited by the same shell-less content check.
3. **Run build/package-manager scripts at build time**, never as container startup commands (`mix assets.deploy`, `npm run build`, `bun run build`, `cargo build`, etc.).
4. **Never add a shell, a shell shim, or a `/bin/sh` symlink** — `mkImage` fails the build if any enters the application tree or Nix store closure.

---

## Per-Language Reference

### Elixir / Erlang (BEAM)

*Status: Supported by `mkImage` (`release` mode) and verified in `test/container_integration.sh`.*

| Shell-Dependent Pattern | Failure Behavior in a `hako` Image | Shell-Free Replacement |
| --- | --- | --- |
| `System.shell/2` | Raises `ErlangError` with `:enoent` because `/bin/sh` is absent. | `System.cmd("/app/bin/tool", [arg1, arg2])` |
| `:os.cmd/1` | **Silent failure (does not raise):** returns `[]` (empty charlist) with no exception and no output. | `System.cmd("/app/bin/tool", [arg1, arg2])` or `Port.open({:spawn_executable, "/app/bin/tool"}, [:binary, :exit_status, args: [arg1, arg2]])` |
| `Port.open({:spawn, "tool arg1"}, opts)` | Splits strings heuristically and searches `PATH`; fails asynchronously when `PATH` or the binary is absent. | `Port.open({:spawn_executable, "/app/bin/tool"}, [:binary, :exit_status, args: ["arg1"]])` |
| Default Mix release shell wrapper (`bin/<app> start`) | Generated shell script requires `/bin/sh` and fails to execute. | Set `include_executables_for: []`, add `&Hako.step/1` with `strict_shellless: true`, and boot via `/bin/hako start`. |

```elixir
# Bad (uses /bin/sh)
{out, 0} = System.shell("convert #{input} #{output}")
:os.cmd(~c"convert #{input} #{output}")

# Good (direct execve, explicit argv, absolute path; bundle the binary in your
# release tree or its runtime dependencies—do not pass `packages` with `release`)
{out, 0} = System.cmd("/app/bin/convert", [input, output])
```

---

### Rust

*Status: Supported by `mkImage` (`exec` mode) and verified in a shell-less `hako` container.*

| Shell-Dependent Pattern | Failure Behavior in a `hako` Image | Shell-Free Replacement |
| --- | --- | --- |
| `Command::new("/bin/sh").args(["-c", cmd])` | Returns `Err(io::Error)` with `io::ErrorKind::NotFound` (`ENOENT`). | `Command::new("/app/bin/tool").args([arg1, arg2])` |
| `Command::new("tool")` (relative name relying on `PATH`) | Returns `Err(io::ErrorKind::NotFound)` because `hako` images do not set `PATH`. | Pass the absolute path `/app/bin/tool` (and add the package to `packages`). |
| `libc::system(...)` / `libc::popen(...)` | **Silent failure if return value is unchecked:** `system()` returns `127 << 8` (`WEXITSTATUS == 127`) without raising/panicking. | Use `std::process::Command::new("/app/bin/tool").args(...)`. |

```rust
use std::process::Command;

// Bad
let _ = Command::new("/bin/sh").args(["-c", "convert in.png out.webp"]).status()?;

// Good
let status = Command::new("/app/bin/convert")
    .args(["in.png", "out.webp"])
    .status()?;
```

---

### Go

*Status: Supported by `mkImage` (`exec` mode) and verified in a shell-less `hako` container.*

| Shell-Dependent Pattern | Failure Behavior in a `hako` Image | Shell-Free Replacement |
| --- | --- | --- |
| `exec.Command("/bin/sh", "-c", cmd)` | Returns `*fs.PathError` wrapping `os.ErrNotExist` (`ENOENT`). | `exec.Command("/app/bin/tool", arg1, arg2)` |
| `exec.Command("tool", ...)` (unqualified name) | Returns `exec.ErrNotFound` (`executable file not found in $PATH`). | Pass the absolute path `/app/bin/tool`. |
| Unstripped Go binaries built inside Nix | May retain a store path reference to `pkgs.go` (which depends on `bash`), causing `mkImage`'s content check to fail. | Build with `CGO_ENABLED=0 go build -trimpath -ldflags="-s -w"` (or `pkgs.buildGoModule`). |

```go
// Bad
cmd := exec.Command("/bin/sh", "-c", "convert in.png out.webp")

// Good
cmd := exec.Command("/app/bin/convert", "in.png", "out.webp")
```

---

### C / Zig

*Status: Supported by `mkImage` (`exec` mode) and verified in `test/container_exec_integration.sh` on `x86_64-linux` and `aarch64-linux`.*

| Shell-Dependent Pattern | Failure Behavior in a `hako` Image | Shell-Free Replacement |
| --- | --- | --- |
| `system("...")` | **Silent failure if return status is unchecked:** returns `127 << 8` (`WIFEXITED && WEXITSTATUS == 127`) because `/bin/sh` cannot be exec'd. | `posix_spawn` or `fork` + `execve` with an explicit `argv` array and absolute path. |
| `popen("...", "r")` | Fails or spawns a child that immediately exits `127` with empty stdout. | `pipe` + `posix_spawn` (with `posix_spawn_file_actions_t`) or `fork` + `dup2` + `execve`. |
| Zig `std.process.Child.init(&.{"/bin/sh", "-c", ...}, alloc)` | Fails with `error.FileNotFound`. | `std.process.Child.init(&.{"/app/bin/tool", arg1, arg2}, alloc)` |

---

### Bun

*Status: Supported by `mkImage` (`exec` mode with `pkgs.bun`) and verified on `x86_64-linux` and `aarch64-linux`.*

| Shell-Dependent Pattern | Failure Behavior in a `hako` Image | Shell-Free Replacement |
| --- | --- | --- |
| `child_process.exec(cmd)` / `execSync(cmd)` | Throws / errors with `ENOENT` because `/bin/sh` is absent. | `Bun.spawn(["/app/bin/tool", arg1, arg2])` or `child_process.execFileSync("/app/bin/tool", [arg1, arg2])` |
| `child_process.spawn("tool", args, { shell: true })` | Fails with `ENOENT` trying to launch `/bin/sh`. | Omit `shell: true` (default is `false`) and pass an absolute binary path. |
| `Bun.spawnSync(["/bin/sh", "-c", ...])` | Throws `ENOENT` or returns `{ success: false, exitCode: 127 }` (non-throwing failure when unchecked). | `Bun.spawnSync(["/app/bin/tool", arg1, arg2])` |
| `bun run start` / `package.json` scripts as container `command` | Runs package-manager script indirection at runtime and often expects `PATH` or shell syntax inside scripts. | Run build scripts at build time; set `hako.json` `command` to `["/app/bin/bun", "/app/dist/server.js"]`. |

```js
// Bad
import { execSync } from "node:child_process";
execSync("convert in.png out.webp");

// Good
const proc = Bun.spawnSync(["/app/bin/convert", "in.png", "out.webp"]);
if (!proc.success) throw new Error(`convert failed: ${proc.exitCode}`);
```

---

### JVM (Java / Kotlin / Scala / Clojure)

*Status: Supported by `mkImage` (`exec` mode with `pkgs.jre_headless`) and verified on `x86_64-linux` and `aarch64-linux`.*

| Shell-Dependent Pattern | Failure Behavior in a `hako` Image | Shell-Free Replacement |
| --- | --- | --- |
| `new ProcessBuilder("/bin/sh", "-c", cmd).start()` | Throws `java.io.IOException` (`Cannot run program "/bin/sh": error=2, No such file or directory`). | `new ProcessBuilder("/app/bin/tool", arg1, arg2).start()` |
| `Runtime.getRuntime().exec("tool arg1 arg2")` (single-string overload, deprecated) | Splits on whitespace only (breaks quoting) and fails with `IOException` without `PATH`. | `new ProcessBuilder("/app/bin/tool", arg1, arg2).start()` |
| Gradle/Maven/sbt wrapper scripts (`./gradlew`, `bin/app` shell launcher) as container `command` | Require `/bin/sh` or `bash` and fail to start. | Build a fat JAR or `jlink` image at build time; set `command` to `["/app/bin/java", "-jar", "/app/app.jar"]`. |

```java
// Bad
new ProcessBuilder("/bin/sh", "-c", "convert in.png out.webp").start();

// Good
Process p = new ProcessBuilder("/app/bin/convert", "in.png", "out.webp").start();
```

---

### Python

*Status: **Not yet packageable with `mkImage` or verified in a `hako` image.** `pkgs.python3` in nixpkgs 25.11 includes `bash` in its runtime closure, so `mkImage`'s content check rejects it. Follow these patterns now so code works without changes once bash-free Python packaging is added.*

| Shell-Dependent Pattern | Expected Failure Behavior Without `/bin/sh` | Shell-Free Replacement |
| --- | --- | --- |
| `os.system(cmd)` | **Silent failure (does not raise):** returns exit status `32512` (`127 << 8` on POSIX) with no Python exception. | `subprocess.run(["/app/bin/tool", arg1, arg2], check=True)` |
| `os.popen(cmd)` | **Silent failure on open:** returns a stream that yields empty output and closes with exit code `127`. | `subprocess.run(["/app/bin/tool", arg1, arg2], capture_output=True, text=True, check=True)` |
| `subprocess.run(cmd, shell=True)` / `Popen(..., shell=True)` | Raises `FileNotFoundError: [Errno 2] No such file or directory: '/bin/sh'`. | Pass a list of strings with `shell=False` (the default) and an absolute executable path. |
| `asyncio.create_subprocess_shell(cmd)` | Raises `FileNotFoundError` for `/bin/sh`. | `asyncio.create_subprocess_exec("/app/bin/tool", arg1, arg2)` |
| Entrypoint scripts via `poetry run`, `uv run`, or shell `entrypoint.sh` | Shell wrappers fail without `/bin/sh` and pull build tools into runtime. | Invoke the interpreter directly in `hako.json` `command`, e.g. `["/app/bin/python3", "-m", "uvicorn", "app:app"]`. |

```python
import subprocess

# Bad (uses /bin/sh; os.system doesn't even raise!)
os.system(f"convert {src} {dst}")
subprocess.run(f"convert {src} {dst}", shell=True, check=True)

# Good (direct execve, explicit argv, absolute path)
subprocess.run(["/app/bin/convert", src, dst], check=True)
```

---

### Node.js

*Status: **Not yet packageable with `mkImage` or verified in a `hako` image.** `pkgs.nodejs` in nixpkgs 25.11 includes `bash` in its runtime closure, so `mkImage`'s content check rejects it. Follow these patterns now so code works without changes once bash-free Node.js packaging is added.*

| Shell-Dependent Pattern | Expected Failure Behavior Without `/bin/sh` | Shell-Free Replacement |
| --- | --- | --- |
| `child_process.exec(cmd, cb)` / `execSync(cmd)` | Fails asynchronously via callback error or throws `Error` with `code: "ENOENT"` (spawn `/bin/sh ENOENT`). | `child_process.execFile("/app/bin/tool", [arg1, arg2], cb)` / `execFileSync(...)` |
| `child_process.spawn(cmd, args, { shell: true })` | Emits `'error'` (`ENOENT`) or sets `result.error` (`spawnSync` does **not** throw when unchecked!). | Use `shell: false` (default) and pass an absolute path: `spawn("/app/bin/tool", [arg1, arg2])`. |
| `npm start` / `pnpm start` / `yarn start` as container `command` | Runs package-manager scripts via `/bin/sh` and requires `npm` at runtime. | Run build scripts (`npm run build`) at build time; set `command` to `["/app/bin/node", "/app/dist/server.js"]`. |

```js
import { execFileSync } from "node:child_process";

// Bad
execSync(`convert ${src} ${dst}`);

// Good
execFileSync("/app/bin/convert", [src, dst]);
```
