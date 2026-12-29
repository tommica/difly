#!/usr/bin/env bash
# Write settings.json under DIFLY_CONFIG_DIR pointing at harmless Python mocks.
# Usage: eval "$(bash .agents/skills/verify-difly/setup-mock-agent-config.sh cli)"
#        eval "$(bash .agents/skills/verify-difly/setup-mock-agent-config.sh acp)"
set -euo pipefail
backend="${1:-cli}"
skill_dir="$(cd "$(dirname "$0")" && pwd)"
config_dir="${DIFLY_CONFIG_DIR:-$(mktemp -d)}"
export DIFLY_CONFIG_DIR="$config_dir"
cli_script="$skill_dir/fixtures/mock_agent_cli.py"
acp_script="$skill_dir/fixtures/mock_agent_acp.py"
chmod +x "$cli_script" "$acp_script"
if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required for mock agent fixtures" >&2
  exit 1
fi
if [[ "$backend" == "acp" ]]; then
  script="$acp_script"
  backend_json="acp"
else
  script="$cli_script"
  backend_json="cli"
fi
python3 - "$config_dir/settings.json" "$backend_json" "$script" <<'PY'
import json, sys
path, backend, script = sys.argv[1:4]
settings = {
    "agent": {
        "backend": backend,
        "command": ["python3", script],
        "prompt_via": "stdin",
    }
}
with open(path, "w", encoding="utf-8") as f:
    json.dump(settings, f, indent=2)
    f.write("\n")
PY
echo "export DIFLY_CONFIG_DIR='$config_dir'"
echo "# settings: $config_dir/settings.json (backend=$backend_json)" >&2