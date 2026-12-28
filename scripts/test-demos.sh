#!/usr/bin/env bash

# Build and test the full CLI tool demos under examples/demos/. Each demo links
# a small native C shim and has its own command-line test suite.

set -u -o pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
VACAC="${VACAC:-$ROOT_DIR/target/release/vacac}"
DEMOS_DIR="$ROOT_DIR/examples/demos"
CC="${CC:-cc}"

case "${VACAC_GC:-precise}" in
    precise) ;;
    off) ;;
    *)
        printf 'error: unsupported VACAC_GC value: %s (supported: precise, off)\n' "$VACAC_GC" >&2
        exit 2
        ;;
esac
VACAC_GC="${VACAC_GC:-precise}"

if [[ ! -x "$VACAC" ]]; then
    printf 'error: vacac executable not found or not executable: %s\n' "$VACAC" >&2
    printf 'Build it first with: cargo build --release\n' >&2
    exit 2
fi
for tool in "$CC" python3; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        printf 'error: required tool not found: %s\n' "$tool" >&2
        exit 2
    fi
done

tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT
log_dir="$tmp_dir/logs"
mkdir -p "$log_dir"

gc_args=("--gc=$VACAC_GC")

build_demo() {
    local name="$1"
    local native="$2"
    local source="$DEMOS_DIR/$name/main.vca"
    local object="$tmp_dir/$name-native.o"
    local binary="$tmp_dir/$name"

    "$VACAC" "$source" --check "${gc_args[@]}" || return 1
    "$CC" -std=c11 -O2 -Wall -Wextra -Wpedantic -c \
        "$DEMOS_DIR/$name/$native" -o "$object" || return 1
    "$VACAC" "$source" --link-object "$object" -O2 "${gc_args[@]}" \
        -o "$binary" || return 1
}

run_demo() {
    local name="$1"
    local native="$2"
    local log="$log_dir/$name.log"
    local status_file="$log_dir/$name.status"

    if ! build_demo "$name" "$native" >"$log" 2>&1; then
        printf 'build\n' > "$status_file"
        return 1
    fi

    case "$name" in
        json)
            if ! "$tmp_dir/json" --self-test >"$log" 2>&1; then
                printf 'test\n' > "$status_file"
                return 1
            fi
            ;;
        vacacut)
            if ! CUT="$tmp_dir/vacacut" python3 "$DEMOS_DIR/vacacut/tests/run.py" >"$log" 2>&1; then
                printf 'test\n' > "$status_file"
                return 1
            fi
            ;;
        vacawc)
            if ! WC="$tmp_dir/vacawc" python3 "$DEMOS_DIR/vacawc/tests/run.py" >"$log" 2>&1; then
                printf 'test\n' > "$status_file"
                return 1
            fi
            ;;
        base64)
            if ! BASE64="$tmp_dir/base64" python3 "$DEMOS_DIR/base64/tests/run.py" >"$log" 2>&1; then
                printf 'test\n' > "$status_file"
                return 1
            fi
            ;;
        base32)
            if ! BASE32="$tmp_dir/base32" python3 "$DEMOS_DIR/base32/tests/run.py" >"$log" 2>&1; then
                printf 'test\n' > "$status_file"
                return 1
            fi
            ;;
    esac
    printf 'ok\n' > "$status_file"
}

demos=(
    "base32:native/base32_native.c"
    "base64:native/base64_native.c"
    "json:native/json_native.c"
    "vacacut:native/cut_native.c"
    "vacawc:native/wc_native.c"
)

pids=()
for entry in "${demos[@]}"; do
    name="${entry%%:*}"
    native="${entry#*:}"
    run_demo "$name" "$native" &
    pids+=($!)
done

for pid in "${pids[@]}"; do
    wait "$pid" || true
done

failed=0
passed=0
for entry in "${demos[@]}"; do
    name="${entry%%:*}"
    status="fail"
    if [[ -f "$log_dir/$name.status" ]]; then
        status="$(<"$log_dir/$name.status")"
    fi
    printf '[CHECK] %s\n' "$name"
    case "$status" in
        ok)
            printf '[TEST]  %s\n' "$name"
            printf '[PASS]  %s\n' "$name"
            passed=$((passed + 1))
            ;;
        build)
            printf '[FAIL]  %s (build)\n' "$name"
            cat "$log_dir/$name.log"
            failed=$((failed + 1))
            ;;
        *)
            printf '[TEST]  %s\n' "$name"
            printf '[FAIL]  %s\n' "$name"
            cat "$log_dir/$name.log"
            failed=$((failed + 1))
            ;;
    esac
done

if (( failed != 0 )); then
    printf '\n%s demo(s) failed.\n' "$failed"
    exit 1
fi
printf '\nAll %d demo(s) built and passed.\n' "$passed"
