# Vaca tool demos

These directories contain complete command-line tools written in Vaca. Each
tool uses a small C shim in `native/` for operating-system support that the
standard library does not expose, and each has its own test suite.

- [`base32/`](base32/) — strict RFC 4648 base32 encoder and decoder, GNU `base32`-compatible.
- [`base64/`](base64/) — strict RFC 4648 base64 encoder and decoder, GNU `base64`-compatible.
- [`json/`](json/) — strict RFC 8259 JSON parser, validator, and pretty-printer.
- [`vacacut/`](vacacut/) — GNU `cut`-compatible byte, character, and field selector.
- [`vacawc/`](vacawc/) — GNU `wc`-compatible line, word, character, byte, and display-width counter.

Each demo has a `README.md` with usage details and a `build.sh` script. From the
repository root, after building the release compiler:

```sh
export PATH="$PWD/target/release:$PATH"

examples/demos/base32/build.sh
examples/demos/base32/tests/run.sh

examples/demos/base64/build.sh
examples/demos/base64/tests/run.sh

examples/demos/vacacut/build.sh
examples/demos/vacacut/tests/run.sh

examples/demos/vacawc/build.sh
examples/demos/vacawc/tests/run.sh

examples/demos/json/build.sh
examples/demos/json/json --self-test
```

To check, build, and test all five in a temporary directory, run:

```sh
scripts/test-demos.sh
```

The script accepts `VACAC=/path/to/vacac`, compiles the native shims with
`${CC:-cc}`, and supports `VACAC_GC=precise` (the default) or `VACAC_GC=off`.
The demos are excluded from `scripts/test-examples.sh`, which only runs
standalone Vaca programs without native linker inputs or command-line arguments.
