#!/usr/bin/env bash
set -euo pipefail

project=$(cd -- "$(dirname -- "$0")" && pwd)
python=${LO_CHESS_PYTHON:-python3.12}
port=${LO_CHESS_GUI_PORT:-48765}

if ! command -v "$python" >/dev/null 2>&1; then
    printf 'Set LO_CHESS_PYTHON to a Python installation with Tk.\n' >&2
    exit 1
fi

exec "$python" -B "$project/console_gui.py" --port "$port" "$@"
