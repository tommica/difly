---
name: verify-difly
description: Run the Difly verification playbook after changing the difly repository. Covers CI static gates, integration tests, CLI smoke checks, settings isolation, and optional native-window tests.
---

# Verify Difly

Use this skill from the **repository root** (`Cargo.toml` present). Commands assume **stable Rust** with `rustfmt` and `clippy`, **Git on PATH**, and on Linux the graphics packages listed in [Linux prerequisites](#linux-prerequisites).

## Quick gate (matches CI)

From `.github/workflows/ci.yml` (same order):

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release
cargo run --locked -- --version
```

Optional wrapper (runs the same steps, stops on first failure):

```sh
bash .agents/skills/verify-difly/run-static-gate.sh
```

CLI help (not in CI but cheap smoke):

```sh
cargo run --locked -- --help
```

Expected `--version` output shape: `difly 0.1.3` (version comes from `Cargo.toml`).

## Pass / fail criteria

| Result | Meaning |
|--------|---------|
| **PASS** | Command exits 0; tests report `test result: ok` with zero failures. |
| **FAIL (regression)** | `fmt`/`clippy`/`build` fails, or any test fails for reasons tied to your change (new assertion, changed behavior). |
| **FAIL (pre-existing on master)** | Same failure on clean `master` without your changes — note it in the PR; do not weaken tests. |
| **Environment limitation** | Headless GPU/surface errors on `ui_workflow` — see [GUI / native window](#gui--native-window-verification); not automatically a product bug. |

Failed commits restore the on-disk Git index byte-for-byte (`src/git.rs` disables fsmonitor and backs up the index); `git_workflow::failed_hook_preserves_index_and_worktree` must pass on Unix CI and local Linux/macOS.

## Linux prerequisites

CI installs these on `ubuntu-latest` before `cargo` steps. Match them on bare Linux agents:

```sh
sudo apt-get update && sudo apt-get install -y \
  pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libfontconfig1-dev libfreetype6-dev libvulkan-dev libudev-dev \
  libx11-dev libx11-xcb-dev libxi-dev libxrender-dev libxrandr-dev \
  libxcb1-dev libxcb-composite0-dev libxcb-randr0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev \
  g++ libstdc++-14-dev
```

`g++` / `libstdc++` are required for linking the GPUI stack (`-lstdc++`). `xvfb` is only needed for optional UI tests (see [GUI / native window](#gui--native-window-verification)).

Edition **2024** (`Cargo.toml`) needs a current **stable** toolchain (not older than the repo’s MSRV in practice).

## Real-repo / workflow verification (no working-tree pollution)

### Integration tests (primary git workflow)

`tests/git_workflow.rs` builds disposable repos with `tempfile` — **no writes under the difly checkout**:

```sh
cargo test --locked --test git_workflow
```

Targeted examples:

```sh
cargo test --locked --test git_workflow selected_hunks_commit
cargo test --locked --test git_workflow merge_resolution
cargo test --locked --test git_workflow older_amend
cargo test --locked --test git_workflow conflict_choices
```

### Demo repository (`scripts/create-demo.sh`)

Creates a **gitignored** `demo-files/` tree (see `.gitignore`) with an initial commit and unstaged edits:

```sh
# Fails if demo-files already exists — remove it first or use a custom name:
rm -rf demo-files
bash scripts/create-demo.sh
# Optional custom directory:
bash scripts/create-demo.sh /tmp/my-difly-demo
```

Manual GUI smoke (interactive; needs a display):

```sh
cargo run -- demo-files
# or: cargo run --locked -- /path/to/repo
```

Do **not** commit `demo-files/`; it is ignored by design.

### Settings persistence (`DIFLY_CONFIG_DIR`)

Settings live in `settings.json` under the user config dir, or under `$DIFLY_CONFIG_DIR/settings.json` when set (`src/settings.rs`).

Verify without touching real user config:

```sh
export DIFLY_CONFIG_DIR="$(mktemp -d)"
cargo test --locked settings::
unset DIFLY_CONFIG_DIR
```

Round-trip behavior is covered by `settings::tests::*` in `src/settings.rs`.

### Library session tests (hunks, amend, conflicts)

```sh
cargo test --locked session::
```

Runs tests in `src/session.rs` (partial commit, revert/undo revert, amend draft restore, merge conflict resolution).

## GUI / native window verification

Opt-in integration test (README + `Cargo.toml` feature `ui-tests`):

```sh
cargo test --locked --features ui-tests --test ui_workflow
```

Implementation: `tests/ui_workflow.rs` delegates to `src/app/native_tests.rs` (`harness = false` — runs as a standalone binary-style test). It exercises partial hunk commit, amend draft restore, revert/undo revert, unified review toggle, external-edit protection, and settings draft persistence via a real GPUI window.

### macOS

Run from a graphical session (Terminal.app). No `xvfb` needed.

### Linux

1. Install [Linux prerequisites](#linux-prerequisites) plus `xvfb` if you lack a display.
2. Prefer a real Wayland/X11 session when available.
3. Headless fallback:

```sh
xvfb-run -a cargo test --locked --features ui-tests --test ui_workflow
```

Many cloud VMs **cannot** create a WGPU surface (`Failed to create surface for any enabled backend`). That is an **environment limitation** on that host, not proof the test is wrong — GitHub Actions `ubuntu-latest` with CI’s graphics packages is the reference Linux environment.

### Visual regressions

There is no screenshot diff harness in-repo. When you have a display:

1. Run `cargo run -- demo-files` (or `scripts/create-demo.sh` first).
2. Exercise file tree, side-by-side edit, unified review, themes, hunk toggles, commit/amend.
3. Capture screen recording or screenshots manually for PR evidence.

On failure of `ui_workflow`, read the panic site in `native_tests.rs` and status strings (`Committed`, `save_failed`, etc.) — assertions encode expected UI/session state.

## Feature map

| User-facing area | Source | Automated coverage |
|------------------|--------|--------------------|
| CLI `--version`, `--help`, repo path arg | `src/main.rs` | CI `cargo run -- --version`; manual `--help` |
| Git scan, commit, amend, merge, hooks | `src/git.rs` | `tests/git_workflow.rs` (37 tests) |
| Hunk diff, revert, conflicts, unified rows | `src/model.rs` | `git_workflow`, `session::tests` |
| Session: autosave, hunk selection, commit request | `src/session.rs` | `session::tests`, `git_workflow` |
| Settings: dark, group_folders, soft_wrap, drafts | `src/settings.rs` | `settings::tests`; `DIFLY_CONFIG_DIR` |
| File tree, partial folder/file inclusion | `src/app/file_tree.rs`, `src/app/view.rs` | `file_tree::tests`, `selection_tests`, `tree_*` in `git_workflow` |
| Side-by-side editors, gutter, scroll sync | `src/app/view.rs`, `src/app/presentation.rs` | `presentation::tests`, `native_tests` (UI) |
| Unified read-only review | `src/app/view.rs` (`unified`), `src/app/native_tests.rs` | `native_tests` |
| Commit / amend / revert UI workflow | `src/app/workflow.rs` | `native_tests`, `git_workflow` |
| Keybindings (Space, F7, Ctrl/Cmd+Enter, …) | `src/app/mod.rs` `bind_keys` | Manual or `ui_workflow` |
| Language detection / syntax | `src/app/language.rs` | `language::tests` |
| Indentation / tab display | `src/app/indentation.rs` | `indentation::tests` |
| Demo repo script | `scripts/create-demo.sh` | Manual `cargo run -- demo-files` |
| CI pipeline | `.github/workflows/ci.yml` | GitHub Actions on push/PR (fmt, clippy, test, release build, `--version`) |
| Tag release / Homebrew tap | `.github/workflows/release.yml` | Maintainer-only (`v*` tags or manual dispatch); not part of this gate |

## Unit tests in the GUI crate

`cargo test --locked --all-targets` also runs embedded tests in `src/main.rs` (app modules) and `src/lib.rs` (`session`, `settings`). Typical counts: **11** lib tests (9 `session`, 2 `settings`), **8** bin tests, **37** `git_workflow` tests on Unix (**33** on Windows — four tests are `#[cfg(unix)]`, including hook and symlink coverage).

## What not to do

- Do not add or run tests under `.cursor/skills/` — project skills belong in `.agents/skills/`.
- Do not commit `demo-files/` or change application Rust/tests to make verification “easier”.
- Do not push to `master`, create release tags, or run `.github/workflows/release.yml` from agent verification — publishing uses maintainer secrets (`HOMEBREW_TAP_TOKEN`); see `packaging/README.md`.
- Verify on a branch and let CI confirm on the PR.