#!/usr/bin/env sh
set -eu

cd "$(dirname "$0")/.."

if [ ! -x ./base32 ]; then
    ./build.sh
fi

exec python3 tests/run.py "$@"
