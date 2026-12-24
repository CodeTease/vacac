#!/usr/bin/env bash

set -u

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
VACAC="${VACAC:-$ROOT_DIR/target/release/vacac}"
EXAMPLES_DIR="$ROOT_DIR/examples"

# The precise tracing collector is the default. VACAC_GC=off selects the legacy
# allocation mode for every example.
case "${VACAC_GC:-precise}" in
    precise) ;;
    off) ;;
    *)
        printf 'error: unsupported VACAC_GC value: %s (supported: precise, off)\n' "$VACAC_GC" >&2
        exit 2
        ;;
esac
VACAC_GC="${VACAC_GC:-precise}"

# Use colors only for interactive output, and honor the NO_COLOR convention.
if [[ -t 1 && "${TERM:-}" != "dumb" && -z "${NO_COLOR:-}" ]]; then
    RESET=$'\033[0m'
    BLUE=$'\033[34m'
    YELLOW=$'\033[33m'
    GREEN=$'\033[32m'
    RED=$'\033[31m'
else
    RESET=''
    BLUE=''
    YELLOW=''
    GREEN=''
    RED=''
fi

if [[ ! -x "$VACAC" ]]; then
    printf 'error: vacac executable not found or not executable: %s\n' "$VACAC" >&2
    printf 'Build it first with: cargo build --release\n' >&2
    exit 2
fi

# The full CLI tools under examples/demos/ have native C shims and command-line
# test suites, so scripts/test-demos.sh builds and tests them separately.
mapfile -d '' examples < <(
    {
        find "$EXAMPLES_DIR" -maxdepth 1 -type f -name '*.vca' -print0
        find "$EXAMPLES_DIR" -mindepth 2 -type f -name main.vca \
            ! -path "$EXAMPLES_DIR/demos/*" -print0
    } | sort -z
)
# Weak references require precise GC, so the weak-reference example is not part
# of the legacy allocation matrix. It remains covered by the default run.
if [[ "$VACAC_GC" == "off" ]]; then
    filtered=()
    for example in "${examples[@]}"; do
        if [[ "${example#"$EXAMPLES_DIR"/}" == "weak_reference.vca" ]]; then
            continue
        fi
        filtered+=("$example")
    done
    examples=("${filtered[@]}")
fi

if (( ${#examples[@]} == 0 )); then
    printf 'error: no .vca examples found in %s\n' "$EXAMPLES_DIR" >&2
    exit 2
fi

tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT
log_dir="$tmp_dir/logs"
mkdir -p "$log_dir"

# Pair each example with a numeric index so its log has a collision-free name.
{
    index=0
    for example in "${examples[@]}"; do
        printf '%s\0%s\0' "$index" "$example"
        index=$((index + 1))
    done
} > "$tmp_dir/list.txt"

run_example() {
    local example="$1"
    local name="${example#"$EXAMPLES_DIR"/}"
    local -a gc_args=()
    if [[ "$VACAC_GC" == "precise" ]]; then
        gc_args+=("--gc=precise")
    else
        gc_args+=("--gc=off")
    fi

    printf '%s[CHECK]%s %s\n' "$BLUE" "$RESET" "$name"
    if ! "$VACAC" "$example" --check "${gc_args[@]}"; then
        printf '%s[FAIL]%s  check: %s\n' "$RED" "$RESET" "$name"
        return 1
    fi

    printf '%s[RUN]%s   %s\n' "$YELLOW" "$RESET" "$name"
    if [[ "${name##*/}" == "read_number.vca" ]]; then
        if ! printf '42\n' | "$VACAC" "$example" --run "${gc_args[@]}"; then
            printf '%s[FAIL]%s  run: %s\n' "$RED" "$RESET" "$name"
            return 1
        fi
    elif ! "$VACAC" "$example" --run "${gc_args[@]}"; then
        printf '%s[FAIL]%s  run: %s\n' "$RED" "$RESET" "$name"
        return 1
    fi

    printf '%s[PASS]%s  %s\n' "$GREEN" "$RESET" "$name"
    return 0
}

# Capture each example's output and record its exit status. Nothing is printed
# while the suite runs; failed logs are replayed once every job has finished.
run_single_test() {
    local index="$1"
    local example="$2"
    local log="$log_dir/$index.log"
    local status

    run_example "$example" >"$log" 2>&1
    status=$?
    printf '%s\n' "$status" > "$log_dir/$index.status"
    return "$status"
}
export -f run_example run_single_test
export VACAC EXAMPLES_DIR VACAC_GC BLUE YELLOW GREEN RED RESET log_dir

jobs_count=$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)

xargs -0 -n 2 -P "$jobs_count" bash -c 'run_single_test "$@"' _ < "$tmp_dir/list.txt"
xargs_status=$?

failed=0
for index in "${!examples[@]}"; do
    status_file="$log_dir/$index.status"
    status=1
    if [[ -f "$status_file" ]]; then
        status="$(<"$status_file")"
    fi
    if [[ "$status" != "0" ]]; then
        failed=$((failed + 1))
        example="${examples[$index]}"
        printf '\n%s===== %s =====%s\n' "$RED" "${example#"$EXAMPLES_DIR"/}" "$RESET"
        if [[ -f "$log_dir/$index.log" ]]; then
            cat "$log_dir/$index.log"
        fi
    fi
done

if (( failed != 0 || xargs_status != 0 )); then
    printf '\n%sSome example check/run failure(s).%s\n' "$RED" "$RESET"
    exit 1
fi

printf '\n%sAll %d example(s) passed check and run.%s\n' "$GREEN" "${#examples[@]}" "$RESET"
