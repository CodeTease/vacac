#!/usr/bin/env sh
set -eu

cd "$(dirname "$0")/.."

if [ ! -x ./base64 ]; then
    ./build.sh
fi

exec python3 tests/run.py "$@"
