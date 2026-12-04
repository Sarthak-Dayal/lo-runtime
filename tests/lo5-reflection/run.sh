#!/usr/bin/env sh
# Run the reflection allocation and construction suite on native x86-64 Linux.
set -eu
suite=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$suite/../.." && pwd)
compiler=${LO_COMPILER:-$root/compiler/target/release/lo-compiler}
runtime=${LO_RUNTIME:-$root/rust/target/release/liblo_runtime.a}
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
failed=0

for program in "$suite"/ValidPrograms/*.lo "$suite"/RuntimeAbortPrograms/*.lo; do
    stem=${program%.lo}
    name=${stem##*/}
    expected_status=$(sed -nE 's@^// (main method return value:|expected exit code:) @@p' "$program")
    stress_heap=$(sed -n 's|^// gc stress heap: ||p' "$program")
    stdout=$stem.expected.out
    stderr=$stem.expected.err
    [ -f "$stdout" ] || stdout=/dev/null
    [ -f "$stderr" ] || stderr=/dev/null
    for allocator in --linear-scan --spill-all; do
        if ! "$compiler" --native "$program" "$work/test" --runtime "$runtime" "$allocator"; then
            printf 'FAIL %s %s (native build)\n' "$name" "$allocator"
            failed=1
            continue
        fi
        for heap in default $stress_heap; do
            status=0
            (
                unset LO_HEAP_SIZE
                if [ "$heap" != default ]; then
                    export LO_HEAP_SIZE="$heap"
                fi
                export LO_GC_POISON=1
                timeout 15 "$work/test" </dev/null
            ) >"$work/out" 2>"$work/err" || status=$?
            if [ "$status" = "$expected_status" ] &&
                cmp -s "$stdout" "$work/out" && cmp -s "$stderr" "$work/err"; then
                printf 'PASS %s %s heap=%s\n' "$name" "$allocator" "$heap"
            else
                printf 'FAIL %s %s heap=%s (exit %s, expected %s)\n' \
                    "$name" "$allocator" "$heap" "$status" "$expected_status"
                diff -u "$stdout" "$work/out" || :
                diff -u "$stderr" "$work/err" || :
                failed=1
            fi
        done
    done
done

for program in "$suite"/InvalidPrograms/*.lo; do
    name=${program##*/}
    error=$(sed -n 's|^// expected compile error: ||p' "$program")
    if "$compiler" --check "$program" >"$work/out" 2>"$work/err" ||
        ! grep -Fq "[$error]" "$work/err"; then
        printf 'FAIL %s (expected %s)\n' "$name" "$error"
        cat "$work/err"
        failed=1
    else
        printf 'PASS %s (%s)\n' "$name" "$error"
    fi
done

exit "$failed"
