#!/usr/bin/env sh
set -eu

cd "$(dirname "$0")/.."

if [ ! -x ./wc ]; then
    ./build.sh
fi

exec python3 tests/run.py "$@"
