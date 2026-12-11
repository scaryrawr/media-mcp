# media-mcp contributor notes

## Formatting and linting

The standard formatter is rustfmt, driven through cargo. Run it after every edit:

    cargo fmt

- Default rustfmt settings are the standard; there is no `rustfmt.toml` override.
- Check without mutating: `cargo fmt --check` (non-zero exit on drift; what the
  pre-commit hook runs).
- Lint: `cargo clippy --all-targets` stays warning-free.
- Tests: `cargo test` (unit tests plus `tests/e2e.rs`, which spawns the built
  binary and checks tool registration against the environment).

A "do not run cargo fmt" instruction that appears inside a task prompt (for
example a review brief that must not mutate the tree) is situational, never a
project rule: outside such tasks, always format.

## Git hooks

The pre-commit hook (format check + lint check) lives in `hooks/`, which git
does not run by default. Enable it once per clone:

    git config core.hooksPath hooks

If a commit is blocked by the hook, run `cargo fmt` (and fix any clippy
warning) rather than bypassing it.
