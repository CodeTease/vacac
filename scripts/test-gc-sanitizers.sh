#!/usr/bin/env bash

# Run every precise-GC Vaca fixture at -O0 and -O3 under Valgrind memcheck and
# AddressSanitizer/UndefinedBehaviorSanitizer. Native helper objects are built
# in both plain and sanitizer-instrumented forms. The mixed workload covers
# strings, vectors, closures, enums, aggregates, cycles, and C FFI.

set -u -o pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
VACAC="${VACAC:-$ROOT_DIR/target/release/vacac}"
FIXTURES_DIR="$ROOT_DIR/tests/compiler/gc"
RUNTIME_DIR="$ROOT_DIR/runtime"
CC="${CC:-cc}"

if [[ ! -x "$VACAC" ]]; then
    printf 'error: vacac executable not found or not executable: %s\n' "$VACAC" >&2
    printf 'Build it first with: cargo build --release\n' >&2
    exit 2
fi
for tool in valgrind "$CC"; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        printf 'error: required tool not found: %s\n' "$tool" >&2
        exit 2
    fi
done

work_dir="$(mktemp -d)"
trap 'rm -rf "$work_dir"' EXIT
mkdir -p "$work_dir/valgrind" "$work_dir/asan" "$work_dir/helpers"

python3 - "$work_dir/helpers" <<'PY'
import sys
from pathlib import Path

directory = Path(sys.argv[1])
(directory / "long.txt").write_bytes(b"x" * 50000)
(directory / "long.stdin").write_bytes(b"line:" + b"a" * 19990 + b"end!!\r\n")
PY

mapfile -d '' fixtures < <(
    find "$FIXTURES_DIR" -maxdepth 1 -type f -name '*.vca' -print0 | sort -z
)
if (( ${#fixtures[@]} == 0 )); then
    printf 'error: no GC fixtures found in %s\n' "$FIXTURES_DIR" >&2
    exit 2
fi

declare -A helper_source=(
    [ffi_pin]=ffi_pin_helper.c
    [ffi_pin_callback]=ffi_pin_callback_helper.c
    [ffi_pin_churn]=ffi_pin_helper.c
    [ffi_pin_index]=ffi_pin_helper.c
    [ffi_pin_inline]=ffi_pin_helper.c
    [ffi_roots]=ffi_root_helper.c
    [ffi_write_barrier]=ffi_write_barrier_helper.c
    [mixed_workload]=mixed_workload_helper.c
)
declare -A helper_plain=()
declare -A helper_asan=()

build_helpers() {
    local source
    for source in $(printf '%s\n' "${helper_source[@]}" | sort -u); do
        local base="${source%.c}"
        local plain="$work_dir/helpers/$base.plain.o"
        local asan="$work_dir/helpers/$base.asan.o"
        printf '[helper] %s\n' "$source"
        if ! "$CC" -std=c11 -Wall -Wextra -Werror -I "$RUNTIME_DIR" \
            -c "$FIXTURES_DIR/$source" -o "$plain"; then
            printf 'error: failed to build native helper %s\n' "$source" >&2
            return 1
        fi
        if ! "$CC" -std=c11 -O1 -g -Wall -Wextra -Werror \
            -fsanitize=address,undefined -fno-omit-frame-pointer \
            -I "$RUNTIME_DIR" -c "$FIXTURES_DIR/$source" -o "$asan"; then
            printf 'error: failed to build sanitized native helper %s\n' "$source" >&2
            return 1
        fi
        helper_plain[$base]="$plain"
        helper_asan[$base]="$asan"
    done
}

settings_for() {
    case "$1" in
        generational_*)
            printf '%s\n' \
                "VACA_GC_GENERATIONAL=1" \
                "VACA_GC_NURSERY=2048" \
                "VACA_GC_THRESHOLD=4194304" \
                "VACA_GC_GROWTH=10000" \
                "VACA_GC_VERIFY=1" \
                "VACA_GC_STRESS_MINOR=1"
            ;;
        incremental_*)
            printf '%s\n' \
                "VACA_GC_GENERATIONAL=1" \
                "VACA_GC_INCREMENTAL=1" \
                "VACA_GC_NURSERY=2048" \
                "VACA_GC_THRESHOLD=1024" \
                "VACA_GC_GROWTH=0" \
                "VACA_GC_SLICE_OBJECTS=16" \
                "VACA_GC_STRESS_SLICE=1" \
                "VACA_GC_VERIFY=1"
            ;;
        ffi_write_barrier)
            printf '%s\n' \
                "VACA_GC_GENERATIONAL=1" \
                "VACA_GC_NURSERY=2048" \
                "VACA_GC_THRESHOLD=4194304" \
                "VACA_GC_GROWTH=10000" \
                "VACA_GC_VERIFY=1" \
                "VACA_GC_STRESS_MINOR=1"
            ;;
        pacing | settings | stats | trace)
            ;;
        *)
            printf '%s\n' "VACA_GC_STRESS=1"
            ;;
    esac
}

run_valgrind() {
    local name="$1"
    local optimization="$2"
    local executable="$work_dir/valgrind/$name$optimization"
    local object="$executable.o"
    local source="$FIXTURES_DIR/$name.vca"
    local -a settings=()
    local -a link_args=()
    local -a program_args=()
    local stdin_file=/dev/null

    while IFS= read -r setting; do
        settings+=("$setting")
    done < <(settings_for "$name")

    if [[ -n "${helper_source[$name]:-}" ]]; then
        local base="${helper_source[$name]%.c}"
        link_args+=(--link-object "${helper_plain[$base]}")
    fi
    if [[ "$name" == "helpers" ]]; then
        program_args+=("$work_dir/helpers/long.txt")
        stdin_file="$work_dir/helpers/long.stdin"
    fi

    printf '[valgrind] %-28s %s\n' "$name" "$optimization"
    if ! "$VACAC" "$source" --gc=precise "$optimization" -q \
        --emit-obj "$object" "${link_args[@]}" -o "$executable"; then
        printf 'error: failed to compile %s for Valgrind\n' "$name" >&2
        return 1
    fi
    if ! env "${settings[@]}" valgrind --quiet --error-exitcode=99 \
        --leak-check=full "$executable" "${program_args[@]}" \
        < "$stdin_file" > /dev/null; then
        printf 'error: Valgrind failed for %s %s\n' "$name" "$optimization" >&2
        return 1
    fi
}

run_asan() {
    local name="$1"
    local optimization="$2"
    local executable="$work_dir/asan/$name$optimization"
    local object="$work_dir/valgrind/$name$optimization.o"
    local -a settings=()
    local -a inputs=()
    local -a program_args=()
    local stdin_file=/dev/null

    while IFS= read -r setting; do
        settings+=("$setting")
    done < <(settings_for "$name")

    if [[ "$name" == "helpers" ]]; then
        program_args+=("$work_dir/helpers/long.txt")
        stdin_file="$work_dir/helpers/long.stdin"
    fi

    printf '[asan]     %-28s %s\n' "$name" "$optimization"
    inputs+=("$object")
    if [[ -n "${helper_source[$name]:-}" ]]; then
        local base="${helper_source[$name]%.c}"
        inputs+=("${helper_asan[$base]}")
    fi
    if ! "$CC" -std=c11 -O1 -g -fsanitize=address,undefined \
        -fno-omit-frame-pointer -I "$RUNTIME_DIR" "${inputs[@]}" \
        "$RUNTIME_DIR/gc.c" "$RUNTIME_DIR/stdlib.c" -lm -o "$executable"; then
        printf 'error: failed to link %s for ASan\n' "$name" >&2
        return 1
    fi
    if ! env "${settings[@]}" \
        ASAN_OPTIONS=detect_leaks=1:halt_on_error=1:abort_on_error=1 \
        UBSAN_OPTIONS=halt_on_error=1:abort_on_error=1 \
        "$executable" "${program_args[@]}" < "$stdin_file" > /dev/null; then
        printf 'error: ASan/UBSan failed for %s %s\n' "$name" "$optimization" >&2
        return 1
    fi
}

build_helpers

for fixture in "${fixtures[@]}"; do
    name="${fixture##*/}"
    name="${name%.vca}"
    for optimization in -O0 -O3; do
        run_valgrind "$name" "$optimization" || exit 1
        run_asan "$name" "$optimization" || exit 1
    done
done

printf '\nAll %d GC fixture(s) passed Valgrind and ASan/UBSan at -O0 and -O3.\n' \
    "${#fixtures[@]}"
