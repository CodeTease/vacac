# Diagnostics

## Parser recovery

When parsing fails, the compiler attempts to recover at top-level declaration boundaries and within function bodies and match arms, reporting further syntax errors from later declarations, statements, and arms where possible. Recovery is best-effort: malformed declarations or nested constructs may be skipped, and any parser or module-loading diagnostics stop compilation before semantic checking and code generation.

Recovery reports multiple diagnostics where possible in recovery order, not necessarily source order.

## Source locations

Diagnostics use one-based source line and column numbers. Columns count Unicode scalar values (a tab is one source column); human-readable excerpts expand tabs to four-column stops and align carets using the same scalar-value convention. Messages name a whole character rather than a single UTF-8 byte, so an unexpected `λ` or `€` is reported verbatim and control characters are escaped as `\u{7}`.

## Hints, notes, and fix-its

A diagnostic may carry related notes and suggestions. Notes explain the primary error or point at a related declaration, which may live in another file. Suggestions are either plain help or a concrete edit.

```text
vacac: main.vca:3:5: expected `;`, found `return`
 3 |     return value;
   |     ^^^^^^
help: insert `;` after this binding
  --> main.vca:2:18
 2 |     let value = 1
   |                  ^
```

Fix-its are never applied automatically. The compiler prints an edit only when the target is a project file read from disk, its path survives UTF-8, and the expected source text still matches the snapshot the diagnostic was produced from. Otherwise the suggestion degrades to a plain help message. Edits use one-based Unicode scalar columns like every other span; an insertion has `column == end_column`.

Current fix-its cover a missing semicolon after a complete binding, global initializer, or import; changing a `let` reference binding to `const`; and a unique close misspelling of a struct literal field.

## JSON diagnostics

JSON diagnostics always contain `severity`, `file`, `line`, `column`, `end_column`, and `message`; unavailable file or location values are `null`. `notes` and `suggestions` arrays are present only when nonempty. Pass `--json` to render errors as JSON.

A note has a `message` and, when it has a location, a `location` object with `file`, `line`, `column`, and `end_column`. A help suggestion has only a `message`. A fix-it adds `applicability` and an `edit` object:

```json
{
  "severity": "error",
  "file": "main.vca",
  "line": 3,
  "column": 5,
  "end_column": 11,
  "message": "expected `;`, found `return`",
  "suggestions": [
    {
      "message": "insert `;` after this binding",
      "applicability": "machine_applicable",
      "edit": {
        "file": "main.vca",
        "line": 2,
        "column": 18,
        "end_column": 18,
        "expected": "",
        "replacement": ";"
      }
    }
  ]
}
```

A cross-file note adds a location naming the other source, for example `{"message":"declared here without `pub`","location":{"file":"math.vca","line":1,"column":1,"end_column":3}}`.

`applicability` is `machine_applicable` for an unambiguous local correction and `maybe_incorrect` when the edit is plausible but the user may have intended something else. The edit range is half-open and zero-width when `column == end_column`. Tools must apply an edit only to the exact source version that produced the diagnostic: `expected` detects a stale replacement but an empty `expected` cannot detect a stale insertion point on its own.
