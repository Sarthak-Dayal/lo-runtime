#!/usr/bin/env sh
# Compile one LO demo to a native binary next to its source, then run it.
#
#   demos/run-demo.sh <program.lo> [stdin-file]
#
# Reflection needs native x86-64 Linux. On any other machine this script
# reruns itself inside Docker (image: $LO_DOCKER_IMAGE, default
# cs378h-native:latest). The compiler and runtime builds are cached in the
# Docker volume lo-demo-cache.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
program=$(CDPATH= cd -- "$(dirname -- "$1")" && pwd)/$(basename -- "$1")
input=${2:-}
if [ -n "$input" ]; then
    input=$(CDPATH= cd -- "$(dirname -- "$input")" && pwd)/$(basename -- "$input")
fi

# Not on x86-64 Linux: run this same script inside the container.
if [ "$(uname -s)-$(uname -m)" != "Linux-x86_64" ]; then
    image=${LO_DOCKER_IMAGE:-cs378h-native:latest}
    exec docker run --rm --platform linux/amd64 \
        -v "$root":/repo -v lo-demo-cache:/cache -w /repo \
        -e CARGO_TARGET_DIR_BASE=/cache \
        "$image" sh "demos/run-demo.sh" \
        "${program#"$root"/}" ${input:+"${input#"$root"/}"}
fi

# Build the compiler and runtime once.
target=${CARGO_TARGET_DIR_BASE:-$root}
compiler=${LO_COMPILER:-}
runtime=${LO_RUNTIME:-}
if [ -z "$compiler" ]; then
    CARGO_TARGET_DIR=${CARGO_TARGET_DIR_BASE:+$target/compiler} \
        cargo build -q --release --manifest-path "$root/compiler/Cargo.toml"
    compiler=${CARGO_TARGET_DIR_BASE:+$target/compiler/release/lo-compiler}
    compiler=${compiler:-$root/compiler/target/release/lo-compiler}
fi
if [ -z "$runtime" ]; then
    CARGO_TARGET_DIR=${CARGO_TARGET_DIR_BASE:+$target/rust} \
        cargo build -q --release --manifest-path "$root/rust/Cargo.toml"
    runtime=${CARGO_TARGET_DIR_BASE:+$target/rust/release/liblo_runtime.a}
    runtime=${runtime:-$root/rust/target/release/liblo_runtime.a}
fi

# Compile: demos/inspector/inspector.lo -> demos/inspector/inspector
binary=${program%.lo}
"$compiler" --native "$program" "$binary" --runtime "$runtime"

if [ -n "$input" ]; then
    "$binary" < "$input"
else
    "$binary"
fi
