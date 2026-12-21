# shell-less-guidance Specification

## Purpose
Tell developers and coding agents which language features need a shell, and what to use instead, so applications packaged with `hako` work in images that contain no shell or shim.

## Requirements

### Requirement: Shell-dependent language features are documented

The repository SHALL document, for Elixir/Erlang, Python, Node.js, Bun, Go, Rust, and the JVM, the common APIs and startup patterns that need a shell, how each fails in a `hako` image, and a replacement that passes an explicit argv array. The guide SHALL call out failures that do not raise an error, such as Python's `os.system()` returning a status code. It SHALL state which runtimes `mkImage` currently supports separately from the language guidance, so guidance for Python or Node.js does not imply that their nixpkgs packages can be packaged.

#### Scenario: Developer looks up a failing call

- **WHEN** a developer's code uses `System.shell/2`, `:os.cmd/1`, `subprocess.run(..., shell=True)`, `os.system()`, `child_process.exec()`, or an `npm start` entrypoint
- **THEN** the guide identifies it as shell-dependent and shows a replacement that does not use a shell

### Requirement: Agent skill prevents shell-dependent code

The repository SHALL provide an agent skill at `skills/hako-shell-less/SKILL.md` whose description triggers when an agent writes, reviews, or packages application code for a `hako` image. The skill SHALL direct agents to pass argv arrays directly to executables, to check dependencies as well as application code for shell use, to run package-manager scripts at build time, and to list required external programs in `packages`. It SHALL prohibit adding a shell, a shell shim, or a bypass of the `mkImage` check, and SHALL tell agents to report to the user when a dependency cannot work without a shell. The skill and the guide SHALL use one shared reference for per-language rules so they cannot disagree.

#### Scenario: Agent writes code that launches an external program

- **WHEN** an agent using the skill adds image conversion to a Python, Node.js, or Elixir application that will run in a `hako` image
- **THEN** the skill directs it to call the program with an argv array and add the program to `packages`, not to use a shell command string

#### Scenario: Dependency requires a shell

- **WHEN** an agent finds that a required dependency invokes `/bin/sh` at runtime
- **THEN** the skill directs it to report the dependency and propose a replacement or a different base image, not to add a shell or shim

### Requirement: Shell guidance is verified against real runtimes

Each documented failure and replacement for a runtime that `mkImage` supports SHALL be exercised in a shell-less container test. Guidance for a runtime that is not yet supported SHALL be marked as not verified in a `hako` image.

#### Scenario: Elixir guidance matches container behavior

- **WHEN** the container integration tests run the documented shell-dependent call and its replacement in the BEAM fixture image
- **THEN** the shell-dependent call fails as documented and the replacement succeeds
