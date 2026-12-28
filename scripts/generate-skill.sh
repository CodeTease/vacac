#!/usr/bin/env bash
# Generate the Vaca skill (SKILL.md) from the repo docs.
# Usage: scripts/generate-skill.sh [output-path]
#
# The generated skill is a single markdown file suitable for ~/.agents/skills/vaca/SKILL.md
# or inclusion in an AI agent's context.
#
# If no output path is given, writes to SKILL.md in the repo root.

set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
    echo "Usage: $0 [output-path]"
    echo ""
    echo "Generates SKILL.md from docs/. Default output: ./SKILL.md"
    echo "To install as an skill: $0 ~/.agents/skills/vaca/SKILL.md"
    exit 0
fi

OUTPUT="${1:-SKILL.md}"

cat > "$OUTPUT" <<'HEADER'
---
name: vaca
description: Write, edit, review, or debug Vaca (.vca) programs for the vacac compiler. Use for Vaca syntax, types, traits, generics, closures, references, modules, the standard library, C FFI, and compiler CLI usage.
---

# Skill: vaca

Vaca is a statically typed, compiled language with Rust-like syntax but its own
rules. This skill consolidates the language reference, standard library, and
compiler usage from the vacac repository docs.

**GitBook**: <https://codetease.gitbook.io/vaca> (canonical online docs)

**Repo docs**: `docs/` in the vacac workspace (source of truth for this skill)

---

HEADER

# Workflow section with quick examples
cat >> "$OUTPUT" <<'WORKFLOW'
## Quick workflow

Use `vacac` on PATH, or build from the vacac repo with `cargo build --release`.

```sh
vacac program.vca --check      # parse, typecheck, verify LLVM IR
vacac program.vca --run        # compile to temp dir and run
vacac program.vca -o program   # build executable
vacac program.vca -O2 -o program
```

Default GC is precise mark/sweep; `--gc=off` selects leak-until-exit.

Before finishing, verify with `--check` and, when behavior matters, `--run`.

---

WORKFLOW

# Append usage docs
echo "## Compiler usage" >> "$OUTPUT"
echo "" >> "$OUTPUT"
# Skip the title line from usage.md
tail -n +2 docs/usage.md >> "$OUTPUT"
echo "" >> "$OUTPUT"
echo "---" >> "$OUTPUT"
echo "" >> "$OUTPUT"

# Language reference - concatenate all language docs
echo "## Language reference" >> "$OUTPUT"
echo "" >> "$OUTPUT"

for doc in docs/language/syntax.md \
           docs/language/runtime.md \
           docs/language/strings.md \
           docs/language/control-flow.md \
           docs/language/arrays.md \
           docs/language/vectors.md \
           docs/language/structs.md \
           docs/language/enums.md \
           docs/language/tuples-and-destructuring.md \
           docs/language/generics.md \
           docs/language/traits.md \
           docs/language/functions-and-closures.md \
           docs/language/references-and-pointers.md \
           docs/language/recoverable-errors.md \
           docs/language/globals.md \
           docs/language/modules.md; do
    # Convert top-level headings to ### to nest under Language reference
    sed -E 's/^# (.+)/### \1/' "$doc" >> "$OUTPUT"
    echo "" >> "$OUTPUT"
done

echo "---" >> "$OUTPUT"
echo "" >> "$OUTPUT"

# Standard library
echo "## Standard library" >> "$OUTPUT"
echo "" >> "$OUTPUT"
tail -n +2 docs/stdlib.md >> "$OUTPUT"
echo "" >> "$OUTPUT"
echo "---" >> "$OUTPUT"
echo "" >> "$OUTPUT"

# C FFI
echo "## C FFI" >> "$OUTPUT"
echo "" >> "$OUTPUT"
tail -n +2 docs/c-ffi.md >> "$OUTPUT"
echo "" >> "$OUTPUT"
echo "---" >> "$OUTPUT"
echo "" >> "$OUTPUT"

# Diagnostics (brief)
echo "## Diagnostics" >> "$OUTPUT"
echo "" >> "$OUTPUT"
tail -n +2 docs/diagnostics.md >> "$OUTPUT"
echo "" >> "$OUTPUT"
echo "---" >> "$OUTPUT"
echo "" >> "$OUTPUT"

# Verification checklist for agents
cat >> "$OUTPUT" <<'CHECKLIST'
## Verification checklist for agents

1. Match required signatures: `fn main() -> i64`, explicit parameter/result
   types, `-> unit` where no value is returned.
2. Prefer simple, readable Vaca; avoid Rust-only features (`mut`, `&str`, `impl`
   methods, `dyn`, `?` on mismatched error types, `..=`, compound assignment).
3. Import standard-library items with `use std::module::{...};`.
4. Check with `vacac file.vca --check`; fix all diagnostics.
5. Run with `vacac file.vca --run` (test both GC modes for FFI code).
6. For module projects, pass the root `main.vca` path.

## Common mistakes

- Naming a local twice in the same scope; missing `;` after a statement.
- Mixing `i64`/`f32`/`f64` without explicit conversion.
- Using `+=`, `++`, `mut`, `dyn`, method syntax, or `..=` ranges.
- `if` without `else` or with mismatched branch types.
- `match` missing wildcard for integer/float, or missing enum/bool variants.
- Missing type annotation on `vec_new()` or empty array literal.
- Borrowing `&mut` into `let` instead of `const`, or storing/capturing refs.
- Using unit as parameter/field/element.
- Partial turbofish or >512 generic instances.
- Assuming `Vec` copies deeply or compares element-wise (vectors alias).
CHECKLIST

echo "" >> "$OUTPUT"
echo "---" >> "$OUTPUT"
echo "" >> "$OUTPUT"
echo "*Generated from vacac docs on $(date -Idate). Regenerate with \`scripts/generate-skill.sh\`.*" >> "$OUTPUT"

echo "Generated: $OUTPUT ($(wc -l < "$OUTPUT") lines)"
