#!/usr/bin/env bash

# Run precise-GC Vaca fixtures at -O0 and -O3 under Valgrind memcheck and
# AddressSanitizer/UndefinedBehaviorSanitizer. Runtime objects and native helpers
# are precompiled once in plain and sanitizer-instrumented forms, and fixture
# pairs run in parallel.

set -u -o pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
VACAC="${VACAC:-$ROOT_DIR/target/release/vacac}"
FIXTURES_DIR="$ROOT_DIR/tests/compiler/gc"
RUNTIME_DIR="$ROOT_DIR/runtime"
CC="${CC:-cc}"

usage() {
    cat <<'EOF'
Usage: scripts/test-gc-sanitizers.sh [options] [fixture...]

Options:
  --filter <substr>       Run only fixtures whose name contains <substr> (repeatable)
  --opt <O0|O3|-O0|-O3>   Optimization level(s) to run (repeatable; default: -O0, -O3)
  --tool <valgrind|asan>  Sanitizer tool(s) to run (repeatable; default: valgrind, asan)
  -j, --jobs <N>          Parallel worker count (default: detected CPU count)
  -h, --help              Show this help
EOF
}

filters=()
optimizations=()
tools=()
jobs_count=""

append_unique_opt() {
    local value="$1"
    local existing
    for existing in "${optimizations[@]}"; do
        if [[ "$existing" == "$value" ]]; then
            return 0
        fi
    done
    optimizations+=("$value")
}

append_unique_tool() {
    local value="$1"
    local existing
    for existing in "${tools[@]}"; do
        if [[ "$existing" == "$value" ]]; then
            return 0
        fi
    done
    tools+=("$value")
}

while (( $# > 0 )); do
    case "$1" in
        --filter)
            if (( $# < 2 )); then
                printf 'error: --filter requires a pattern\n' >&2
                exit 2
            fi
            filters+=("$2")
            shift 2
            ;;
        --opt)
            if (( $# < 2 )); then
                printf 'error: --opt requires -O0 or -O3\n' >&2
                exit 2
            fi
            case "$2" in
                O0|-O0) append_unique_opt "-O0" ;;
                O3|-O3) append_unique_opt "-O3" ;;
                *)
                    printf 'error: unsupported --opt value: %s (expected -O0 or -O3)\n' "$2" >&2
                    exit 2
                    ;;
            esac
            shift 2
            ;;
        --tool)
            if (( $# < 2 )); then
                printf 'error: --tool requires valgrind or asan\n' >&2
                exit 2
            fi
            case "$2" in
                valgrind|asan) append_unique_tool "$2" ;;
                *)
                    printf 'error: unsupported --tool value: %s (expected valgrind or asan)\n' "$2" >&2
                    exit 2
                    ;;
            esac
            shift 2
            ;;
        -j|--jobs)
            if (( $# < 2 )) || ! [[ "$2" =~ ^[1-9][0-9]*$ ]]; then
                printf 'error: --jobs requires a positive integer\n' >&2
                exit 2
            fi
            jobs_count="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            printf 'error: unknown option: %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
        *)
            filters+=("$1")
            shift
            ;;
    esac
done

if (( ${#optimizations[@]} == 0 )); then
    optimizations=(-O0 -O3)
fi
if (( ${#tools[@]} == 0 )); then
    tools=(valgrind asan)
fi

use_valgrind=0
use_asan=0
for tool in "${tools[@]}"; do
    if [[ "$tool" == "valgrind" ]]; then
        use_valgrind=1
    elif [[ "$tool" == "asan" ]]; then
        use_asan=1
    fi
done

if [[ -z "$jobs_count" ]]; then
    jobs_count=$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)
fi

if [[ ! -x "$VACAC" ]]; then
    printf 'error: vacac executable not found or not executable: %s\n' "$VACAC" >&2
    printf 'Build it first with: cargo build --release\n' >&2
    exit 2
fi
if ! command -v "$CC" >/dev/null 2>&1; then
    printf 'error: required tool not found: %s\n' "$CC" >&2
    exit 2
fi
if (( use_valgrind )) && ! command -v valgrind >/dev/null 2>&1; then
    printf 'error: required tool not found: valgrind\n' >&2
    exit 2
fi

mapfile -d '' all_fixtures < <(
    find "$FIXTURES_DIR" -maxdepth 1 -type f -name '*.vca' -print0 | sort -z
)
fixtures=()
for fixture in "${all_fixtures[@]}"; do
    name="${fixture##*/}"
    name="${name%.vca}"
    if (( ${#filters[@]} == 0 )); then
        fixtures+=("$fixture")
    else
        matched=0
        for pattern in "${filters[@]}"; do
            if [[ "$name" == *"$pattern"* ]]; then
                matched=1
                break
            fi
        done
        if (( matched )); then
            fixtures+=("$fixture")
        fi
    fi
done

if (( ${#fixtures[@]} == 0 )); then
    printf 'error: no GC fixtures matched in %s\n' "$FIXTURES_DIR" >&2
    exit 2
fi

work_dir="$(mktemp -d)"
trap 'rm -rf "$work_dir"' EXIT
mkdir -p "$work_dir/valgrind" "$work_dir/asan" "$work_dir/helpers" "$work_dir/logs"

python3 - "$work_dir/helpers" <<'PY'
import sys
from pathlib import Path

directory = Path(sys.argv[1])
(directory / "long.txt").write_bytes(b"x" * 50000)
(directory / "long.stdin").write_bytes(b"line:" + b"a" * 19990 + b"end!!\r\n")
PY

helper_for() {
    case "$1" in
        ffi_pin|ffi_pin_churn|ffi_pin_index|ffi_pin_inline)
            printf '%s\n' "ffi_pin_helper.c"
            ;;
        ffi_pin_callback)
            printf '%s\n' "ffi_pin_callback_helper.c"
            ;;
        ffi_roots)
            printf '%s\n' "ffi_root_helper.c"
            ;;
        ffi_write_barrier)
            printf '%s\n' "ffi_write_barrier_helper.c"
            ;;
        mixed_workload)
            printf '%s\n' "mixed_workload_helper.c"
            ;;
    esac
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

build_helpers() {
    local -a pids=()
    local source
    for source in \
        ffi_pin_callback_helper.c \
        ffi_pin_helper.c \
        ffi_root_helper.c \
        ffi_write_barrier_helper.c \
        mixed_workload_helper.c
    do
        local base="${source%.c}"
        local plain="$work_dir/helpers/$base.plain.o"
        local asan="$work_dir/helpers/$base.asan.o"
        printf '[helper] %s\n' "$source"
        if (( use_valgrind || use_asan )); then
            "$CC" -std=c11 -Wall -Wextra -Werror -I "$RUNTIME_DIR" \
                -c "$FIXTURES_DIR/$source" -o "$plain" &
            pids+=($!)
        fi
        if (( use_asan )); then
            "$CC" -std=c11 -O2 -g -Wall -Wextra -Werror \
                -fsanitize=address,undefined -fno-omit-frame-pointer \
                -I "$RUNTIME_DIR" -c "$FIXTURES_DIR/$source" -o "$asan" &
            pids+=($!)
        fi
    done

    if (( use_asan )); then
        for runtime_source in gc.c stdlib.c concurrency.c threads.c; do
            local base="${runtime_source%.c}"
            printf '[runtime] %s (asan/ubsan)\n' "$runtime_source"
            "$CC" -std=c11 -O2 -g -fsanitize=address,undefined \
                -fno-omit-frame-pointer -I "$RUNTIME_DIR" \
                -c "$RUNTIME_DIR/$runtime_source" \
                -o "$work_dir/helpers/$base.asan.o" &
            pids+=($!)
        done
    fi

    local pid
    for pid in "${pids[@]}"; do
        if ! wait "$pid"; then
            printf 'error: failed to build native helper or runtime object\n' >&2
            return 1
        fi
    done
}

compile_fixture_object() {
    local name="$1"
    local optimization="$2"
    local executable="$work_dir/valgrind/$name$optimization"
    local object="$executable.o"
    local source="$FIXTURES_DIR/$name.vca"
    local helper
    local -a link_args=()

    helper="$(helper_for "$name")"
    if [[ -n "$helper" ]]; then
        local base="${helper%.c}"
        link_args+=(--link-object "$work_dir/helpers/$base.plain.o")
    fi

    if ! "$VACAC" "$source" --gc=precise "$optimization" -q \
        --emit-obj "$object" "${link_args[@]}" -o "$executable"; then
        printf 'error: failed to compile %s (%s)\n' "$name" "$optimization" >&2
        return 1
    fi
}

run_valgrind() {
    local name="$1"
    local optimization="$2"
    local executable="$work_dir/valgrind/$name$optimization"
    local -a settings=()
    local -a program_args=()
    local stdin_file=/dev/null

    while IFS= read -r setting; do
        settings+=("$setting")
    done < <(settings_for "$name")

    if [[ "$name" == "helpers" ]]; then
        program_args+=("$work_dir/helpers/long.txt")
        stdin_file="$work_dir/helpers/long.stdin"
    fi

    printf '[valgrind] %-28s %s\n' "$name" "$optimization"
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
    local helper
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
    helper="$(helper_for "$name")"
    if [[ -n "$helper" ]]; then
        local base="${helper%.c}"
        inputs+=("$work_dir/helpers/$base.asan.o")
    fi
    inputs+=(
        "$work_dir/helpers/gc.asan.o"
        "$work_dir/helpers/stdlib.asan.o"
        "$work_dir/helpers/concurrency.asan.o"
        "$work_dir/helpers/threads.asan.o"
    )
    if ! "$CC" -std=c11 -O2 -g -fsanitize=address,undefined \
        -fno-omit-frame-pointer "${inputs[@]}" -lm -pthread -o "$executable"; then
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

run_case() {
    local index="$1"
    local name="$2"
    local optimization="$3"
    local log="$work_dir/logs/$index.log"
    local status=0

    {
        compile_fixture_object "$name" "$optimization" || exit 1
        if (( use_valgrind )); then
            run_valgrind "$name" "$optimization" || exit 1
        fi
        if (( use_asan )); then
            run_asan "$name" "$optimization" || exit 1
        fi
    } >"$log" 2>&1 || status=$?

    printf '%s\n' "$status" > "$work_dir/logs/$index.status"
    if (( status == 0 )); then
        printf '[PASS] %-28s %s\n' "$name" "$optimization"
    else
        printf '[FAIL] %-28s %s\n' "$name" "$optimization"
    fi
    return "$status"
}

export -f helper_for settings_for compile_fixture_object run_valgrind run_asan run_case
export VACAC FIXTURES_DIR CC work_dir use_valgrind use_asan

build_helpers || exit 1

declare -a task_names=()
declare -a task_opts=()
{
    index=0
    for fixture in "${fixtures[@]}"; do
        name="${fixture##*/}"
        name="${name%.vca}"
        for optimization in "${optimizations[@]}"; do
            task_names+=("$name")
            task_opts+=("$optimization")
            printf '%s\0%s\0%s\0' "$index" "$name" "$optimization"
            index=$((index + 1))
        done
    done
} > "$work_dir/tasks.txt"

xargs -0 -n 3 -P "$jobs_count" bash -c 'run_case "$@"' _ < "$work_dir/tasks.txt"
xargs_status=$?

failed=0
for index in "${!task_names[@]}"; do
    status_file="$work_dir/logs/$index.status"
    status=1
    if [[ -f "$status_file" ]]; then
        status="$(<"$status_file")"
    fi
    if [[ "$status" != "0" ]]; then
        failed=$((failed + 1))
        printf '\n===== %s %s =====\n' "${task_names[$index]}" "${task_opts[$index]}" >&2
        if [[ -f "$work_dir/logs/$index.log" ]]; then
            cat "$work_dir/logs/$index.log" >&2
        fi
    fi
done

if (( failed != 0 || xargs_status != 0 )); then
    printf '\n%d GC sanitizer task(s) failed.\n' "$failed" >&2
    exit 1
fi

printf '\nAll %d GC fixture(s) passed (%s) at %s.\n' \
    "${#fixtures[@]}" "${tools[*]}" "${optimizations[*]}"
