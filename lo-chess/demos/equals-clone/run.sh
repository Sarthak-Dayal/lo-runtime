#!/usr/bin/env sh
# Compile and run equals_clone.lo.
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$here/../run-demo.sh" "$here/equals_clone.lo"
