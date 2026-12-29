---
name: verify-difly
description: Run the Difly verification playbook after changing the difly repository. Covers CI static gates, integration tests, agent drawer/ACP/CLI backends, blast-radius analysis, CLI smoke checks, settings isolation, and optional native-window tests.
---

# Verify Difly

Use this skill from the **repository root** (`Cargo.toml` present). Commands assume **stable Rust** with `rustfmt` and `clippy`, **Git on PATH**, **Python 3 on PATH** for agent mock tests, and on Linux the graphics packages listed in [Linux prerequisites](#linux-prerequisites).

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

`cargo test --locked --all-targets` includes agent subprocess tests (Python mocks) and blast-radius unit tests; CI runs the same command.

## Pass / fail criteria

| Result | Meaning |
|--------|---------|
| **PASS** | Command exits 0; tests report `test result: ok` with zero failures. |
| **FAIL (regression)** | `fmt`/`clippy`/`build` fails, or any test fails for reasons tied to your change (new assertion, changed behavior). |
| **FAIL (pre-existing on master)** | Same failure on clean `master` without your changes — note it in the PR; do not weaken tests. |
| **Environment limitation** | Headless GPU/surface errors on `ui_workflow`, or **no Python 3** when running agent mock tests — see below; not automatically a product bug. |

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
  g++ libstdc++-14-dev python3 mesa-vulkan-drivers scrot xvfb
```

`g++` / `libstdc++` are required for linking the GPUI stack (`-lstdc++`). `python3` is required for `src/agent/cli.rs` and `src/agent/acp.rs` mock-agent tests (`agent::test_sync::mock_interpreter_command` tries `python3` then `python`; Windows tries `py -3`). `mesa-vulkan-drivers` (lavapipe) provides software Vulkan so GPUI can render under `xvfb`. Set `XDG_RUNTIME_DIR` (for example `mkdir -p /tmp/xdg && export XDG_RUNTIME_DIR=/tmp/xdg`) and run under `DISPLAY=:1` or `xvfb-run -a`.

Edition **2024** (`Cargo.toml`) needs a current **stable** toolchain (not older than the repo’s MSRV in practice).

## Agent drawer (read-only) and backends

The bottom **agent drawer** (`src/app/agent_drawer.rs`) streams diff context to an external agent. It is **read-only**: no file edits from the drawer; caller refs can open read-only previews for paths outside the current diff. Replies render as Markdown via gpui-kit `TextView`; the transcript scrolls above the quick-ask row while the header and input stay fixed.

- **CLI backend** (`settings.agent.backend = "cli"`): spawns `settings.agent.command`, delivers prompt via stdin or final argv (`prompt_via` in `src/settings.rs`).
- **ACP backend** (`backend = "acp"`): JSON-RPC over stdio (`src/agent/acp.rs`, permissions in `src/agent/acp/permission.rs`).

Configure via the `agent` object in `settings.json` (loaded from `DIFLY_CONFIG_DIR` or the normal config dir). Empty `command` shows inline help in the drawer.

### Automated verification

Agent tests spawn short-lived Python mocks and share a process-wide lock (`src/agent/test_sync.rs`) so they do not race:

```sh
cargo test --locked agent::
cargo test --locked settings::agent
```

ACP coverage includes write-permission denial (`agent::acp::permission` tests). Context packing and ref parsing: `agent::context`, `agent::refs`.

### Manual drawer smoke (isolated config)

Use bundled harmless mocks (no repo writes):

```sh
rm -rf demo-files && bash scripts/create-demo.sh
eval "$(bash .agents/skills/verify-difly/setup-mock-agent-config.sh cli)"
# or: eval "$(… setup-mock-agent-config.sh acp)"
cargo run --locked -- demo-files
```

In the app: **Ctrl/Cmd+Shift+A** toggles the drawer (`ToggleAgent` in `src/app/mod.rs`). Send any prompt; expect mock stdout/ACP text in the transcript. Confirm the status line still states read-only behavior. Use a temp `DIFLY_CONFIG_DIR` from the setup script so real user settings are untouched.

Fixtures: `.agents/skills/verify-difly/fixtures/mock_agent_cli.py`, `mock_agent_cli_markdown.py` (long Markdown reply for drawer scroll/render checks), `mock_agent_acp.py`.

## Blast-radius indicators

Static caller/test heuristics for the current diff (`src/blast_radius.rs`), UI in `src/app/blast_radius_ui.rs` (header pill, popover, sidebar badges). Refreshed when the session reloads (`refresh_blast_radius`). **Ask semantic blast radius** opens the agent drawer with a preset prompt (`ask_semantic_blast_radius`).

```sh
cargo test --locked blast_radius::
```

Manual: after `create-demo.sh`, open a repo with changes and confirm the blast pill/popover; optional **Check callers** quick prompt when an agent command is configured.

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

Settings live in `settings.json` under the user config dir, or under `$DIFLY_CONFIG_DIR/settings.json` when set (`src/settings.rs`). Includes `agent` (`AgentSettings`, `AgentBackendKind`, `PromptDelivery`).

Verify without touching real user config:

```sh
export DIFLY_CONFIG_DIR="$(mktemp -d)"
cargo test --locked settings::
unset DIFLY_CONFIG_DIR
```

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

Implementation: `tests/ui_workflow.rs` delegates to `src/app/native_tests.rs` (`harness = false` — runs as a standalone binary-style test). It exercises partial hunk commit, amend draft restore, revert/undo revert, unified review toggle, external-edit protection, settings draft persistence, and an agent-drawer block (`src/app/agent_drawer_tests.rs` + `agent_drawer_harness.rs`): mock CLI, release-file mock proving the UI stays interactive during an in-flight turn (tree click + Stop + quick resend), real `PlatformInput` wheel/clicks/drag keystrokes against probed bounds, scroll-to-turn alignment, inline ref link grid-click, ref chip click, prompt+Send second turn, and drag-select (clipboard copy is best-effort under xvfb).

### macOS

Run from a graphical session (Terminal.app). No `xvfb` needed.

### Linux

1. Install [Linux prerequisites](#linux-prerequisites) plus `xvfb` if you lack a display.
2. Prefer a real Wayland/X11 session when available.
3. Headless fallback (software Vulkan + xvfb):

```sh
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp/xdg-runtime}"
mkdir -p "$XDG_RUNTIME_DIR"
xvfb-run -a cargo test --locked --features ui-tests --test ui_workflow
```

Optional drawer screenshot while the smoke block runs:

```sh
AGENT_DRAWER_SCREENSHOT=/opt/cursor/artifacts/agent-drawer-top.png \
  xvfb-run -a cargo test --locked --features ui-tests --test ui_workflow
```

Without `mesa-vulkan-drivers` (or a real GPU stack), GPUI may fail with `Failed to create surface for any enabled backend`.

### Visual regressions

There is no screenshot diff harness in-repo. When you have a display:

1. Run `cargo run -- demo-files` (or `scripts/create-demo.sh` first).
2. Exercise file tree, side-by-side edit, unified review, blast pill, agent drawer (with mock config; `mock_agent_cli_markdown.py` for long Markdown), themes, hunk toggles, commit/amend.
3. Capture screen recording or screenshots manually for PR evidence, or set `AGENT_DRAWER_SCREENSHOT` when running `ui_workflow` (see above).

On failure of `ui_workflow`, read the panic site in `native_tests.rs` and status strings (`Committed`, `save_failed`, etc.) — assertions encode expected UI/session state.

## Feature map

| User-facing area | Source | Automated coverage |
|------------------|--------|--------------------|
| CLI `--version`, `--help`, repo path arg | `src/main.rs` | CI `cargo run -- --version`; manual `--help` |
| Git scan, commit, amend, merge, hooks | `src/git.rs` | `tests/git_workflow.rs` (37 on Unix) |
| Hunk diff, revert, conflicts, unified rows | `src/model.rs` | `git_workflow`, `session::tests` |
| Session: autosave, hunk selection, commit request | `src/session.rs` | `session::tests`, `git_workflow` |
| Settings: theme, drafts, **agent** command/backend | `src/settings.rs` | `settings::tests` (incl. `agent_*`); `DIFLY_CONFIG_DIR` |
| **Read-only agent drawer** (Ctrl/Cmd+Shift+A) | `src/app/agent_drawer.rs` | `agent::cli`, `agent::acp` (+ mocks); manual + fixtures |
| **Agent CLI backend** | `src/agent/cli.rs`, `src/agent/backend.rs` | `cli::tests` |
| **Agent ACP backend** | `src/agent/acp.rs`, `src/agent/acp/permission.rs` | `acp::tests`, `permission::tests` |
| Diff context / refs for agents | `src/agent/context.rs`, `src/agent/refs.rs` | `context::tests`, `refs::tests` |
| **Blast-radius pill, popover, badges** | `src/blast_radius.rs`, `src/app/blast_radius_ui.rs` | `blast_radius::tests`; manual |
| File tree, partial folder/file inclusion | `src/app/file_tree.rs`, `src/app/view.rs` | `file_tree::tests`, `selection_tests`, `tree_*` in `git_workflow` |
| Side-by-side editors, gutter, scroll sync | `src/app/view.rs`, `src/app/presentation.rs` | `presentation::tests`, `native_tests` (UI) |
| Unified read-only review | `src/app/view.rs` (`unified`), `src/app/native_tests.rs` | `native_tests` |
| Commit / amend / revert UI workflow | `src/app/workflow.rs` | `native_tests`, `git_workflow` |
| Keybindings (Space, F7, Ctrl/Cmd+Enter, agent toggle, …) | `src/app/mod.rs` `bind_keys` | Manual or `ui_workflow` |
| Language detection / syntax | `src/app/language.rs` | `language::tests` |
| Indentation / tab display | `src/app/indentation.rs` | `indentation::tests` |
| Demo repo script | `scripts/create-demo.sh` | Manual `cargo run -- demo-files` |
| CI pipeline | `.github/workflows/ci.yml` | GitHub Actions on push/PR (fmt, clippy, test, release build, `--version`) |
| Tag release / Homebrew tap | `.github/workflows/release.yml` | Maintainer-only (`v*` tags or manual dispatch); not part of this gate |

## Unit tests in the GUI crate

`cargo test --locked --all-targets` runs embedded tests in `src/lib.rs` (`session`, `settings`, `agent`, `blast_radius`), `src/main.rs` (app modules), and `tests/git_workflow.rs`. Typical counts on Unix: **35** lib tests (9 `session`, 4 `settings`, 15 `agent`, 7 `blast_radius`), **8** bin tests, **37** `git_workflow` integration tests (**80** total). On Windows, four `git_workflow` tests are `#[cfg(unix)]` (**76** total).

## What not to do

- Do not add or run tests under `.cursor/skills/` — project skills belong in `.agents/skills/`.
- Do not commit `demo-files/` or change application Rust/tests to make verification “easier”.
- Do not configure the agent drawer to mutate the repository; Difly keeps agent interaction read-only.
- Do not push to `master`, create release tags, or run `.github/workflows/release.yml` from agent verification — publishing uses maintainer secrets (`HOMEBREW_TAP_TOKEN`); see `packaging/README.md`.
- Verify on a branch and let CI confirm on the PR.