#!/usr/bin/env bash
set -euo pipefail

project=$(cd -- "$(dirname -- "$0")" && pwd)
port=${LO_CHESS_GUI_PORT:-48765}

if [[ ! -x "$project/chess-console" ]]; then
    printf 'Missing chess-console. See the native build instructions in README.md.\n' >&2
    exit 1
fi

cd -- "$project"
if [[ $(uname -s) == Linux && $(uname -m) == x86_64 ]]; then
    export LO_CHESS_GUI_PORT="$port"
    exec ./chess-console
fi

docker_args=(run --pull=never --rm -i --platform linux/amd64)
if [[ -t 0 && -t 1 ]]; then
    docker_args+=(-t)
fi
exec docker "${docker_args[@]}" -v "$project:/chess" -w /chess \
    -p "127.0.0.1:$port:$port" -e "LO_CHESS_GUI_PORT=$port" -e LO_CHESS_GUI_BIND_ALL=1 \
    cs378h-native:latest ./chess-console
