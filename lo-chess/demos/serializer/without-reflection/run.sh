#!/usr/bin/env sh
# Compile and run serializer.lo.
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$here/../../run-demo.sh" "$here/serializer.lo"
