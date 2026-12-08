#!/usr/bin/env sh
# Compile and run inspector.lo.
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$here/../run-demo.sh" "$here/inspector.lo"
