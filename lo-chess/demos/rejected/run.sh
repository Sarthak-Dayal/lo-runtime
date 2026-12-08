#!/usr/bin/env sh
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
failed=0

reject() {
    label=$1
    expected_status=$2
    diagnostic=$3
    shift 3

    printf '\n%s\n' "$label"
    status=0
    output=$("$here/../run-demo.sh" "$@" 2>&1) || status=$?
    printf '%s\n' "$output"
    if [ "$status" -eq "$expected_status" ] && printf '%s\n' "$output" | grep -Fq "$diagnostic"; then
        printf 'Rejected as expected (exit %s).\n' "$status"
    else
        printf 'Expected exit %s and diagnostic %s, got exit %s.\n' "$expected_status" "$diagnostic" "$status" >&2
        failed=1
    fi
}

reject 'invalid class name type' 1 E_TYPE_MISMATCH --check "$here/rejected-class-name.lo"
reject 'field index out of range' 140 'lo_reflect: index out of range' "$here/rejected-field-index.lo"
reject 'wrong field type' 140 'lo_reflect: type mismatch' "$here/rejected-field-type.lo"
reject 'wrong reference type' 140 'lo_reflect: value type mismatch' "$here/rejected-reference-type.lo"
exit "$failed"
