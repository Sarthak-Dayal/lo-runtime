#!/usr/bin/env bash
set -euo pipefail

project=$(cd -- "$(dirname -- "$0")" && pwd)
if [[ $# != 1 ]]; then
    printf 'Usage: %s OUTPUT\n' "$0" >&2
    exit 2
fi
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
    printf 'Build the console in the x86-64 Linux course environment.\n' >&2
    exit 2
fi
compiler=${LO_COMPILER:-"$project/../lo-runtime-lo5/compiler/target/release/lo-compiler"}
runtime=${LO_RUNTIME:-"$project/../lo-runtime-lo5/rust/target/release/liblo_runtime.a"}
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
{
    cat "$project"/serial/*.lo "$project"/engine/*.lo "$project"/engine/pieces/*.lo
    for source in "$project"/console/*.lo; do
        if [[ ${source##*/} != StoreConfig.lo ]]; then cat "$source"; fi
    done
    cat "${LO_CHESS_STORE_SOURCE:-"$project/console/StoreConfig.lo"}"
} > "$scratch/chess.lo"
"$compiler" --emit-asm "$scratch/chess.lo" "$scratch/chess.s"
gcc -std=c11 -Wall -Wextra -Werror -static -Wl,--wrap=lo_read_string,--wrap=lo_print_string -o "$1" \
    "$scratch/chess.s" "$project/native/console_bridge.c" "$project/native/json_text.c" \
    "$runtime" -lm -lpthread -ldl
