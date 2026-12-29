#!/usr/bin/env bash
# Smoke-test the agent drawer under xvfb: mock Markdown CLI, scroll, screenshot.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
config_dir="${DIFLY_CONFIG_DIR:-$(mktemp -d)}"
export DIFLY_CONFIG_DIR="$config_dir"
script="$root/.agents/skills/verify-difly/fixtures/mock_agent_cli_markdown.py"
chmod +x "$script"
python3 - "$config_dir/settings.json" "$script" <<'PY'
import json, sys
path, script = sys.argv[1:3]
settings = {
    "agent": {
        "backend": "cli",
        "command": ["python3", script],
        "prompt_via": "stdin",
    }
}
open(path, "w", encoding="utf-8").write(json.dumps(settings, indent=2) + "\n")
PY
[[ -d demo-files ]] || bash scripts/create-demo.sh
export LIBGL_ALWAYS_SOFTWARE=1
export WGPU_POWER_PREF=low_power
artifact_dir="${ARTIFACT_DIR:-/opt/cursor/artifacts}"
mkdir -p "$artifact_dir"
shot="$artifact_dir/agent-drawer-markdown-xvfb.png"
log="$artifact_dir/agent-drawer-xvfb.log"
rm -f "$shot" "$log"
xvfb-run -a bash -c '
  cd "$0"
  target/debug/difly demo-files >"$1" 2>&1 &
  app=$!
  sleep 4
  wid=$(xdotool search --name difly 2>/dev/null | head -1 || true)
  if [[ -z "$wid" ]]; then
    wid=$(xdotool search --class difly 2>/dev/null | head -1 || true)
  fi
  if [[ -n "$wid" ]]; then
    xdotool windowactivate --sync "$wid"
    sleep 0.5
    xdotool key --clearmodifiers ctrl+shift+a
    sleep 1
    xdotool key --clearmodifiers Tab Tab Tab
    xdotool key --clearmodifiers Return
    sleep 0.5
    xdotool type --delay 12 "markdown smoke"
    xdotool key Return
    sleep 3
    scrot -u "$2" || scrot "$2"
  else
    echo "no difly window id for xdotool" >>"$1"
  fi
  kill "$app" 2>/dev/null || true
  wait "$app" 2>/dev/null || true
' "$root" "$log" "$shot"
if [[ ! -f "$shot" ]]; then
  echo "GUI smoke failed: no screenshot at $shot" >&2
  tail -40 "$log" >&2 || true
  exit 1
fi
echo "Wrote $shot"