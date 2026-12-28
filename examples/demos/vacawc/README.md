# vacawc

A GNU `wc`-compatible line, word, character, byte, and maximum-line-length
counter written in Vaca and compiled with `vacac` 0.14+.

The counting engine, UTF-8 decoder, option parser, totals/width layout, and
diagnostics are implemented in `main.vca`. The small C file in `native/`
supplies only operating-system support that Vaca's standard library does not
expose: raw byte reads, locale character classification/display width, `stat`
size queries, and the NUL-separated name reader for `--files0-from`.

## Files

- `main.vca` — CLI front end and streaming counting logic.
- `native/wc_native.c` — thin libc/POSIX shim (no counting logic).
- `build.sh` — compiles the shim and links `wc` with `vacac`.
- `tests/run.sh`, `tests/run.py` — fixed expectations plus a deterministic
  differential corpus against GNU `wc` when it is installed.

## Build and test

```sh
./build.sh
./tests/run.sh
```

Or invoke the compiler directly:

```sh
mkdir -p build
cc -std=c11 -O2 -Wall -Wextra -Wpedantic -c native/wc_native.c -o build/wc_native.o
vacac main.vca --check
vacac main.vca --link-object build/wc_native.o -O2 -o wc
rm -f wc.o
```

## Usage

```sh
./wc FILE...                 # newlines, words, bytes (default)
./wc -l FILE                 # newlines
./wc -w FILE                 # words
./wc -c FILE                 # bytes
./wc -m FILE                 # UTF-8 characters
./wc -L FILE                 # maximum display width
./wc -lw FILE...             # selected counts, in canonical order
cat FILE | ./wc              # standard input, no file name
cat FILE | ./wc -            # standard input, displayed as "-"
./wc --total=always FILE     # auto (default), always, only, never
./wc --files0-from=LIST      # read NUL-separated file names
```

Supported options: `-c`/`--bytes`, `-m`/`--chars`, `-l`/`--lines`,
`-w`/`--words`, `-L`/`--max-line-length`, `--files0-from=F`, `--total=WHEN`,
`--help`, and `--version`. Long-option prefixes, short-option clusters, option
permutation, `--`, a lone `-` operand, and `POSIXLY_CORRECT` are handled.

## Behavior notes

- Output matches GNU `wc` layout: default counts are `lines words bytes`;
  selected counts always print in the order lines, words, characters, bytes,
  maximum line length. Column widths follow GNU's `stat`-based sizing for
  regular files (with the non-regular-file minimum of 7), and a total line is
  shown for multiple operands or as requested by `--total`.
- Arbitrary file bytes are supported, including NUL and invalid UTF-8. In a
  UTF-8 locale, valid multibyte characters count toward `-m`, printability and
  `wcwidth` follow the C library's locale tables, tabs expand to 8-column
  stops, and invalid byte sequences are counted as bytes but not characters.
  In a single-byte locale, `-m` equals the byte count.
- In UTF-8 locales, non-breaking spaces (`U+00A0`, `U+2007`, `U+202F`,
  `U+2060`) separate words unless `POSIXLY_CORRECT` is set, matching GNU `wc`.
- Inputs are streamed through a fixed 64 KiB buffer (`Vec<i64>`), so memory use
  stays bounded and UTF-8 sequences may cross buffer boundaries safely.
- Exit status is `0` on success and `1` on option, open, read, close, or invalid
  file-name errors.

## Known limits

- Vaca's `std::env::args()` rejects non-UTF-8 command-line arguments; names
  supplied through `--files0-from` are read by the native helper and may contain
  arbitrary non-NUL bytes.
- Non-UTF-8 multibyte locales (for example legacy EUC-JP) are treated as
  single-byte locales. UTF-8 and C/POSIX locales are the supported targets.
- `--version` identifies the implementation as Vaca, not GNU coreutils.
