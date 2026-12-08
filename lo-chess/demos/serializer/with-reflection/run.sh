#!/usr/bin/env sh
# Compile and run serializer.lo. Optional argument: stdin file (default dog.txt).
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$here/../../run-demo.sh" "$here/serializer.lo" "${1:-$here/dog.txt}"
