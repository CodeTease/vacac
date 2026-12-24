#!/usr/bin/env sh
set -eu

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
cd "$SCRIPT_DIR"
mkdir -p build

if [ -z "${VACAC:-}" ]; then
    if command -v vacac >/dev/null 2>&1; then
        VACAC=vacac
    elif [ -x "$SCRIPT_DIR/../../../target/release/vacac" ]; then
        VACAC="$SCRIPT_DIR/../../../target/release/vacac"
    else
        VACAC=vacac
    fi
fi

"${CC:-cc}" -std=c11 -O2 -Wall -Wextra -Wpedantic -c native/json_native.c -o build/json_native.o
"$VACAC" -q main.vca --check
"$VACAC" -q main.vca --link-object build/json_native.o -O2 -o json
rm -f json.o

printf 'Built %s/json\n' "$(pwd)"
