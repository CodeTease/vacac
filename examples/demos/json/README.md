# Vaca JSON parser

A strict [RFC 8259](https://www.rfc-editor.org/rfc/rfc8259) JSON parser,
validator, and pretty-printer written in Vaca and compiled with `vacac` 0.14+.

## Files

- `json.vca` — parser, serializer, and public data types (`parse`, `stringify`, `stringify_pretty`).
- `main.vca` — command-line front end for files or stdin.
- `tests.vca` — 88 built-in parser, serializer, and error-reporting tests.
- `native/json_native.c` — small C shim for UTF-8 scalar encoding and libc `strtod` conversion.
- `build.sh` — compiles the shim and links the `json` binary.

## Build and test

```sh
./build.sh
./json --self-test
```

The native shim is needed because Vaca's standard library does not currently expose a way to
encode a Unicode scalar value as UTF-8 or parse a decimal `f64`. The parser and serializer live
entirely in Vaca; `--check` needs no linking:

```sh
vacac main.vca --check
```

To build without the script:

```sh
cc -std=c11 -O2 -Wall -Wextra -c native/json_native.c -o build/json_native.o
vacac main.vca --link-object build/json_native.o -O2 -o json
```

## CLI usage

```sh
./json data.json              # parse and pretty-print (two-space indent)
./json -c data.json           # parse and print compact JSON
./json --validate data.json   # silent on success; exit 1 on invalid JSON
./json -                      # read from stdin
cat data.json | ./json -c
./json --self-test            # run the built-in test suite
```

Exit codes: `0` success, `1` invalid JSON, `2` usage or I/O error.
Parse errors report a byte offset and a message on stderr.

## Library usage

```vaca
mod json;

use json::{parse, stringify, stringify_pretty, JsonValue};
use std::str::to_string;

fn demo(input: str) -> i64 {
    match parse(input) {
        Ok(value) => {
            println(stringify(value));
            println(stringify_pretty(value));
            0
        },
        Err(error) => {
            println("error at " + to_string(error.offset) + ": " + error.message);
            1
        },
    }
}
```

`JsonValue` has the variants `Null`, `Bool(bool)`, `Number(JsonNumber)`, `String(str)`,
`Array(Vec<JsonValue>)`, and `Object(Vec<JsonMember>)`. Object member order and duplicate keys
are preserved. `JsonNumber` stores the original `raw` lexeme alongside an `f64` `value`, so
round-tripping never loses integer precision or numeric formatting.

## Behavior notes

- Accepts only JSON whitespace (`space`, tab, LF, CR) and rejects trailing commas, comments,
  leading zeros, unescaped control characters, invalid UTF-8, and trailing data.
- Decodes all string escapes, including `\uXXXX` and UTF-16 surrogate pairs. A lone surrogate,
  invalid hex digit, or truncated escape is an error.
- `\u0000` is rejected with a clear error because Vaca strings are NUL-terminated and cannot
  contain embedded NUL bytes.
- Nesting is limited to 256 containers to keep recursive descent safe; exceeding it returns an
  error rather than overflowing the stack.
- Very large numbers such as `1e400` are accepted; `value` follows IEEE 754 (`inf`) while `raw`
  still round-trips exactly.
- `stringify` emits compact JSON; `stringify_pretty` uses two spaces per level, and
  `stringify_pretty_with_indent(value, indent)` accepts a custom indentation unit.
