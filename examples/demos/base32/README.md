# base32 - RFC 4648 Base32 Encoder/Decoder

A GNU `base32`-compatible implementation written in Vaca.

## Features

- Strict RFC 4648 standard base32 alphabet (A-Z, 2-7)
- Proper padding with `=`
- Line wrapping (default 76 characters, configurable)
- Newline tolerance during decoding
- `--ignore-garbage` option for recovering from corrupted input

## Building

From this directory:

```sh
./build.sh
```

Or from the repository root:

```sh
export PATH="$PWD/target/release:$PATH"
examples/demos/base32/build.sh
```

## Usage

```
base32 [OPTION]... [FILE]
```

Base32 encode or decode FILE, or standard input, to standard output.

With no FILE, or when FILE is `-`, read standard input.

### Options

| Option | Description |
|--------|-------------|
| `-d, --decode` | Decode data |
| `-i, --ignore-garbage` | When decoding, ignore non-alphabet characters |
| `-w, --wrap=COLS` | Wrap encoded lines after COLS characters (default 76). Use 0 to disable line wrapping |
| `--help` | Display help and exit |
| `--version` | Output version information and exit |

### Examples

Encode a string:
```sh
echo -n "Hello, World!" | ./base32
# Output: JBSWY3DPFQQFO33SNRSCC===
```

Decode:
```sh
echo "JBSWY3DP" | ./base32 -d
# Output: Hello
```

Encode without line wrapping:
```sh
./base32 -w0 < largefile.bin
```

Encode a file:
```sh
./base32 input.txt > output.b32
```

Decode a file:
```sh
./base32 -d encoded.b32 > decoded.bin
```

Decode with garbage tolerance:
```sh
echo "JBS!!!WY3DP" | ./base32 -di
# Output: Hello
```

## Testing

Run the test suite:

```sh
./tests/run.sh
```

The tests include:
- RFC 4648 test vectors
- Padding edge cases
- Line wrapping verification
- Error handling
- Differential tests against GNU `base32` (when available)

## Implementation Notes

- The encoder outputs a final newline after the encoded data when wrapping
- The decoder accepts and ignores newlines anywhere in the input
- Other whitespace (spaces, tabs, carriage returns) is rejected unless
  `--ignore-garbage` is given
- Invalid group structure (wrong padding positions, incomplete final group)
  is rejected like GNU `base32`, keeping the bytes decoded before the error
- Non-canonical trailing bits inside a padded group are accepted, matching
  GNU `base32`; the encoder itself always emits canonical padding
- Only one input file is accepted (use `-` for stdin)

## Compatibility

This implementation aims to be compatible with GNU coreutils `base32`. The
`--version` output identifies it as a Vaca implementation.

## RFC 4648 Compliance

The standard base32 alphabet from RFC 4648 Section 6:
```
ABCDEFGHIJKLMNOPQRSTUVWXYZ234567
```

Padding character: `=`

Test vectors from RFC 4648:
| Input | Output |
|-------|--------|
| (empty) | (empty) |
| f | MY====== |
| fo | MZXQ==== |
| foo | MZXW6=== |
| foob | MZXW6YQ= |
| fooba | MZXW6YTB |
| foobar | MZXW6YTBOI====== |
