#!/usr/bin/env bash
# Build everything the CodSpeed benchmarks in codspeed.yml run.
#
# - The release compiler, with symbols kept so CodSpeed profiles show function
#   names (the release profile strips them by default).
# - Generated compile-time inputs of three sizes (bench/codspeed/gen_large.py).
# - The precise-GC workloads in bench/cases, compiled at -O3, so the runtime
#   benchmarks measure only the generated program and the GC runtime.
#
# Run from anywhere; outputs go to target/codspeed/.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"

CARGO_PROFILE_RELEASE_STRIP=none \
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only \
    cargo build --release --locked

out=target/codspeed
rm -rf "$out"
mkdir -p "$out/inputs" "$out/cases" "$out/build"

python3 bench/codspeed/gen_large.py "$out/inputs/large.vca" 200
python3 bench/codspeed/gen_large.py "$out/inputs/medium.vca" 50
python3 bench/codspeed/gen_large.py "$out/inputs/small.vca" 10

for source in bench/cases/*.vca; do
    name=$(basename "$source" .vca)
    target/release/vacac -O3 "$source" -o "$out/cases/$name"
done

# Fail early if a runtime workload no longer produces its expected checksum.
python3 - "$out/cases" <<'EOF'
import json, pathlib, subprocess, sys
cases = pathlib.Path(sys.argv[1])
expected = json.loads(pathlib.Path("bench/expected.json").read_text())
for name, checksum in expected.items():
    stdin = pathlib.Path("bench/mixed-input.txt" if name == "mixed" else "bench/input.txt").read_bytes()
    result = subprocess.run([str(cases / name)], input=stdin, capture_output=True, check=True)
    if result.stdout.decode().strip() != str(checksum):
        sys.exit(f"{name}: expected {checksum}, got {result.stdout.decode().strip()}")
EOF
echo "CodSpeed benchmark inputs ready in $out"
