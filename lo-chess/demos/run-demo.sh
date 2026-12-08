#!/usr/bin/env sh
# Compile one LO demo to a native binary next to its source, then run it.
#
#   demos/run-demo.sh [--check] <program.lo> [stdin-file]
#
# Reflection needs native x86-64 Linux. On any other machine this script
# reruns itself inside Docker (image: $LO_DOCKER_IMAGE, default
# cs378h-native:latest). The compiler and runtime builds are cached in the
# Docker volume lo-demo-cache.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
lo_root=${LO_SOURCE_ROOT:-"$root/../lo-runtime-lo5"}
mode=
if [ "${1:-}" = "--check" ]; then
    mode=--check
    shift
fi
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    printf 'Usage: %s [--check] <program.lo> [stdin-file]\n' "$0" >&2
    exit 2
fi
program=$(CDPATH= cd -- "$(dirname -- "$1")" && pwd)/$(basename -- "$1")
input=${2:-}
if [ -n "$input" ]; then
    input=$(CDPATH= cd -- "$(dirname -- "$input")" && pwd)/$(basename -- "$input")
fi

# Not on x86-64 Linux: run this same script inside the container.
if [ "$(uname -s)-$(uname -m)" != "Linux-x86_64" ]; then
    image=${LO_DOCKER_IMAGE:-cs378h-native:latest}
    exec docker run --rm --platform linux/amd64 \
        -v "$root":/repo -v "$lo_root":/lo5:ro -v lo-demo-cache:/cache -w /repo \
        -e CARGO_TARGET_DIR_BASE=/cache -e LO_SOURCE_ROOT=/lo5 \
        "$image" sh "demos/run-demo.sh" ${mode:+"$mode"} \
        "${program#"$root"/}" ${input:+"${input#"$root"/}"}
fi

# Keep compiler and runtime builds separate in the Docker cache.
compiler_target=${CARGO_TARGET_DIR_BASE:+$CARGO_TARGET_DIR_BASE/compiler}
compiler_target=${compiler_target:-$lo_root/compiler/target}
runtime_target=${CARGO_TARGET_DIR_BASE:+$CARGO_TARGET_DIR_BASE/rust}
runtime_target=${runtime_target:-$lo_root/rust/target}
compiler=${LO_COMPILER:-}
runtime=${LO_RUNTIME:-}
if [ -z "$compiler" ]; then
    cargo build -q --release --manifest-path "$lo_root/compiler/Cargo.toml" --target-dir "$compiler_target"
    compiler=$compiler_target/release/lo-compiler
fi
if [ "$mode" = "--check" ]; then
    exec "$compiler" --check "$program"
fi
if [ -z "$runtime" ]; then
    cargo build -q --release --manifest-path "$lo_root/rust/Cargo.toml" --target-dir "$runtime_target"
    runtime=$runtime_target/release/liblo_runtime.a
fi

# Compile: demos/inspector/inspector.lo -> demos/inspector/inspector
binary=${program%.lo}
"$compiler" --native "$program" "$binary" --runtime "$runtime"

if [ -n "$input" ]; then
    "$binary" < "$input"
else
    "$binary"
fi
