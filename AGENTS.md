# Working in hako

## Branches

- `main` tracks tagged releases. Merging a `release/<version>` pull request into `main` triggers Hex publication via `.github/workflows/release.yml` (see `.github/release-runbook.md`) and requires explicit user authorization.
- `develop` is the integration branch.
- Create `feature/<description>` from the latest `develop` and target `develop` for features, fixes, documentation, and OpenSpec changes. Start `release/<version>` from `develop`, target `main`, and merge `main` back into `develop` after publishing. Avoid agent prefixes such as `codex/` or `pi/`.
- Leave merges, release tags, and Hex publication approvals to the repository owner unless explicitly authorized.

## OpenSpec workflow

- Keep feature plans and behavioral specs in `openspec/` using the `spec-driven` schema.
- Validate planning changes with `openspec validate --all --strict --no-interactive` and `git diff --check`.
- Keep numbered `- [ ] X.Y` tasks with explicit verification criteria in `tasks.md`; mark tasks complete only after implementation and verification pass.

## Implementation boundaries

- Keep runtime OCI images `glibc`-based, non-root, and shell-less (no `/bin/sh`, `apk`, `apt`, `curl`, or `musl`), including everything under `/nix/store`. Never add a shell, a shell shim, or a way to bypass this.
- Keep `hako` generic to any Elixir Mix release or self-contained Linux program; application-specific libraries, migrations, and environment defaults belong in consuming repositories.
