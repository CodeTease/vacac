# vacacut

A GNU `cut`-compatible byte, character, and field selector written in Vaca and
compiled with `vacac` 0.14+.

Option parsing, range-list parsing, byte and field selection, output layout,
diagnostics, and coreutils-style quoting are implemented in `main.vca`. The
small C shim in `native/` supplies only operating-system support that Vaca's
text-oriented standard library does not expose: raw byte I/O, raw command-line
arguments, a one-byte string table, and locale initialization.

## Files

- `main.vca` — CLI front end, range parser, selection engines, and diagnostics.
- `native/cut_native.c` — thin libc/POSIX shim (no cutting logic).
- `build.sh` — compiles the shim and links `cut` with `vacac`.
- `tests/run.sh`, `tests/run.py` — fixed expectations plus a deterministic
  differential corpus against GNU `cut` when it is installed.

## Build and test

```sh
./build.sh
./tests/run.sh
```

Or invoke the compiler directly:

```sh
mkdir -p build
cc -std=c11 -O2 -Wall -Wextra -Wpedantic -c native/cut_native.c -o build/cut_native.o
vacac main.vca --check
vacac main.vca --link-object build/cut_native.o -O2 -o cut
rm -f cut.o
```

## Usage

```sh
./cut -b 1,3-5 file                 # bytes 1, 3, 4, 5
./cut -c 2-4 file                   # characters (GNU byte semantics)
./cut -f 1,3 -d : file              # fields 1 and 3, colon-delimited
./cut -f 2- -d : --complement file  # all fields except field 2 and later
./cut -f 1,3 -d : -s file           # suppress lines without a delimiter
./cut -b 1-2,4-5 --output-delimiter=, file
./cut -z -f 2 -d : file             # NUL-terminated records
cat file | ./cut -f 2               # standard input, tab-delimited
```

Supported options:

- `-b`, `--bytes=LIST`
- `-c`, `--characters=LIST`
- `-f`, `--fields=LIST`
- `-d`, `--delimiter=DELIM` (empty argument means NUL)
- `-n` (accepted and ignored, as in GNU `cut`)
- `--complement`
- `-s`, `--only-delimited`
- `--output-delimiter=STRING` (empty argument means NUL)
- `-z`, `--zero-terminated`
- `--help`, `--version`

Long options may be abbreviated to any unambiguous prefix; `--name=value`,
`--name value`, short-option clusters, attached arguments (`-b1,3`), option
permutation, `--`, a lone `-` operand, and `POSIXLY_CORRECT` are handled.

## Behavior notes

- The range parser mirrors GNU coreutils `set-fields.c`, including `N`, `N-`,
  `N-M`, `-M`, comma or blank separators, arbitrary ordering, overlap merging,
  adjacent non-overlapping ranges, complement gaps, and rejection of zero,
  decreasing, endpoint-less, malformed, and out-of-range (`UINTMAX_MAX` and
  above) positions. Very large but valid `uint64_t` positions are saturated to
  `i64::MAX`; any real input stream is far shorter, so this is behaviorally
  identical.
- `-b` and `-c` use GNU's current byte-oriented selection engine through a
  port of `cut_bytes`. Explicit `--output-delimiter` strings are inserted
  between selected ranges, including when a custom delimiter equals the input
  default. Without `--output-delimiter`, no delimiter is inserted between byte
  ranges.
- Field mode is a port of `cut_fields`, including empty leading/trailing
  fields, verbatim passthrough of non-delimited lines, `-s`, complement,
  custom output delimiters, multi-byte output delimiters, and the special
  record-terminator handling when the input delimiter equals the line
  delimiter (`-d $'\n'`, `-z -d ''`, and related combinations).
- Arbitrary input bytes are supported, including NUL and invalid UTF-8, in
  both byte and field modes. `-z` and `-d ''`/`--output-delimiter=''` handle
  NUL delimiters without relying on NUL-terminated Vaca strings.
- `std::env::args()` rejects non-UTF-8 arguments, so the native shim reads raw
  arguments from `/proc/self/cmdline` on Linux. Non-UTF-8 option values and
  file names work, and file names in diagnostics are quoted in coreutils'
  shell-escape-always style.
- Diagnostics and `--help` text follow GNU `cut` 9.4, including locale quote
  marks in `LC_ALL=C` versus UTF-8 locales and the locale-dependent translation
  note in `--help`. Writes are buffered and checked; a failed flush reports
  `cut: write error: ...` and exits 1. Missing or unreadable files are reported
  on stderr, remaining files are still processed, and the exit status is 1.
- Empty records, missing final line terminators (a terminator is supplied),
  repeated `-` operands, multiple files, and mixed stdin/file operands follow
  GNU behavior.

## Known differences and limits

- `--version` identifies this implementation as `cut (Vaca) 0.1.0` rather than
  claiming to be GNU coreutils.
- Diagnostics and help use the literal program name `cut` (matching PATH
  invocation of GNU `cut`) rather than echoing an arbitrary `argv[0]` path.
- Raw argument access and GNU-compatible locale quoting target Linux, which is
  the only platform `vacac` currently supports. If `/proc/self/cmdline` is
  unavailable, the program falls back to `std::env::args()` and therefore only
  accepts UTF-8 arguments in that environment.
- `-c` is byte-based, matching GNU coreutils 9.4's current behavior.
