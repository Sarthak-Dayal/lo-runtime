#!/usr/bin/env bash
set -euo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
root=$(cd -- "$here/../.." && pwd)
cases=(construction dispatch-and-gc shared-layout model-checkpoint static-field-type
       constructor-static-type field-runtime-type null-invoke)

if [[ ${1:-} == --list ]]; then
    printf '%s\n' "${cases[@]}"
    exit 0
fi
if [[ $# == 0 ]]; then
    set -- "${cases[@]}"
fi
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
    printf '%s\n' "These demos run on native x86-64 Linux." >&2
    exit 2
fi

compiler=${LO_COMPILER:-"$root/compiler/target/release/lo-compiler"}
runtime=${LO_RUNTIME:-"$root/rust/target/release/liblo_runtime.a"}
if [[ -z ${LO_COMPILER:-} ]]; then
    cargo build --quiet --release --locked --manifest-path "$root/compiler/Cargo.toml"
fi
if [[ -z ${LO_RUNTIME:-} ]]; then
    cargo build --quiet --release --locked --manifest-path "$root/rust/Cargo.toml"
fi

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

compile_native() {
    "$compiler" --native "$here/$1.lo" "$work/$1" --runtime "$runtime" --linear-scan
}

run_native() {
    LO_HEAP_SIZE=8192 LO_GC_POISON=1 timeout 15 "$work/$1"
}

run_case() {
    local name=$1 stage=$2 expected_status=$3
    local expected_stdout=$4 expected_stderr=$5 input=${6:-}
    local source="$here/$name.lo" status=0 stdout stderr

    printf '\n=== %s ===\n' "$name"
    if [[ $stage == check ]]; then
        "$compiler" --check "$source" >"$work/out" 2>"$work/err" || status=$?
    else
        compile_native "$name"
        printf '%s\n' "$input" >"$work/in"
        run_native "$name" <"$work/in" >"$work/out" 2>"$work/err" || status=$?
    fi
    cat "$work/out" "$work/err"
    stdout=$(<"$work/out")
    stderr=$(<"$work/err")
    # Type-checker diagnostics also include a source location.
    if [[ $stage == check && $stderr == *"$expected_stderr"* ]]; then
        stderr=$expected_stderr
    fi
    if [[ $status != "$expected_status" || $stdout != "$expected_stdout" ||
          $stderr != "$expected_stderr" ]]; then
        printf 'Unexpected result for %s (exit %s, expected %s)\n' \
            "$name" "$status" "$expected_status" >&2
        return 1
    fi
    printf 'Verified exit %s\n' "$status"
}

field_array() {
    local class=$1
    awk -v label="lo_reflect_class_${#class}_$class:" '
        $1 == label { metadata = 1; next }
        metadata && $1 ~ /:$/ { exit }
        metadata && $1 == ".quad" && ++pointers == 2 { print $2; exit }
    ' "$work/shared-layout.s"
}

show_shared_layout() {
    local parcel view manifest flag
    "$compiler" --emit-asm "$here/shared-layout.lo" "$work/shared-layout.s" --linear-scan
    parcel=$(field_array Parcel)
    view=$(field_array ParcelView)
    manifest=$(field_array Manifest)
    flag=$(field_array FlagParcel)

    printf 'Field-array pointers in the emitted assembly\n'
    printf '  %-11s %s\n' Parcel "$parcel" ParcelView "$view" Manifest "$manifest" FlagParcel "$flag"
    if [[ -z $parcel || -z $flag || $parcel != "$view" ||
          $parcel != "$manifest" || $parcel == "$flag" ]]; then
        printf '%s\n' "The emitted field-array pointers differ from the expected sharing." >&2
        return 1
    fi
}

model_checkpoint() {
    local trained="$work/trained.out" restored="$work/restored.out"
    local checkpoint="$work/model.checkpoint" trained_report="$work/trained-report.out"
    local before="$work/before.out" after="$work/after.out"
    local trained_layout restored_layout

    printf '\n=== model-checkpoint ===\n'
    compile_native model-checkpoint
    printf '0\n' | run_native model-checkpoint >"$trained"
    sed '/^$/,$d' "$trained" >"$checkpoint"
    sed '1,/^$/d' "$trained" >"$trained_report"
    printf 'Saved checkpoint\n'
    cat "$checkpoint"

    # The Live Oak input API reads integers. The host decodes the field
    # paths into the order expected by the restore process.
    if ! awk -F= '
        NR == 1 { header = ($0 == "lo-perceptron-v2"); next }
        NF != 2 || $1 !~ /^(bias|weights\.(weight_x|weight_y|weight_xy))$/ ||
            $2 !~ /^-?[0-9]+$/ || ($1 in values) { invalid = 1; next }
        { values[$1] = $2 }
        END {
            if (!header || invalid || NR != 5) exit 1
            print 1
            print values["bias"]
            print values["weights.weight_xy"]
            print values["weights.weight_y"]
            print values["weights.weight_x"]
        }
    ' "$checkpoint" >"$work/restore.in"; then
        printf '%s\n' "Invalid perceptron checkpoint" >&2
        return 1
    fi
    run_native model-checkpoint <"$work/restore.in" >"$restored"

    trained_layout=$(head -n 1 "$trained_report")
    restored_layout=$(head -n 1 "$restored")
    tail -n +2 "$trained_report" >"$before"
    tail -n +2 "$restored" >"$after"
    printf 'Trained field order  %s\n' "$trained_layout"
    printf 'Restored field order %s\n' "$restored_layout"
    cat "$after"

    if [[ $trained_layout != 'Perceptron bias weights' ||
          $restored_layout != 'RestoredPerceptron weights bias' ||
          $(tail -n 1 "$after") != 'held-out matches 8/8' ]] ||
       ! cmp -s "$before" "$after"; then
        printf '%s\n' "Checkpoint verification failed" >&2
        diff -u "$before" "$after" >&2 || :
        return 1
    fi
    printf '%s\n' "Verified identical scores and predictions in a fresh process"
}

for name in "$@"; do
    case "$name" in
        construction)
            run_case "$name" native 0 'selected class CachedTask
allocate priority 0, label [], ready false
new_instance priority 7, label [cache], ready true' '' 1
            ;;
        dispatch-and-gc)
            run_case "$name" native 0 'override result 28
replacement chain ends after 200 links true
schema after GC BulkMetric extends Metric
first field units has type int
first method score takes int and returns int' ''
            ;;
        shared-layout)
            run_case "$name" native 0 'Parcel has units 3
ParcelView has units 23
Manifest has units 11
FlagParcel has units of type bool and value true' ''
            show_shared_layout
            ;;
        model-checkpoint)
            model_checkpoint
            ;;
        static-field-type)
            run_case "$name" check 1 '' '[E_REFLECT_VALUE_TYPE]'
            ;;
        constructor-static-type)
            run_case "$name" native 140 'argument evaluated with runtime class PrivateKey
passing a PrivateKey cast
Gate constructor ran
passing an expression declared as Key
argument evaluated with runtime class PrivateKey' 'lo_reflect: argument type mismatch'
            ;;
        field-runtime-type)
            run_case "$name" native 140 'stored InboundFile
attempting to store OutboundFile' 'lo_reflect: value type mismatch'
            ;;
        null-invoke)
            run_case "$name" native 102 'receiver evaluated
method name evaluated
argument evaluated' 'lo_reflect: null receiver'
            ;;
        *)
            printf 'Unknown demo %s. Use --list for choices.\n' "$name" >&2
            exit 2
            ;;
    esac
done
