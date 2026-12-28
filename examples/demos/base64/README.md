# base64 - RFC 4648 Base64 Encoder/Decoder

A GNU `base64`-compatible implementation written in Vaca.

## Features

- Strict RFC 4648 standard base64 alphabet (A-Z, a-z, 0-9, +, /)
- Proper padding with `=`
- Line wrapping (default 76 characters, configurable)
- Whitespace tolerance during decoding
- `--ignore-garbage` option for recovering from corrupted input

## Building

From this directory:

```sh
./build.sh
```

Or from the repository root:

```sh
export PATH="$PWD/target/release:$PATH"
examples/demos/base64/build.sh
```

## Usage

```
base64 [OPTION]... [FILE]
```

Base64 encode or decode FILE, or standard input, to standard output.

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
echo -n "Hello, World!" | ./base64
# Output: SGVsbG8sIFdvcmxkIQ==
```

Decode:
```sh
echo "SGVsbG8sIFdvcmxkIQ==" | ./base64 -d
# Output: Hello, World!
```

Encode without line wrapping:
```sh
./base64 -w0 < largefile.bin
```

Encode a file:
```sh
./base64 input.txt > output.b64
```

Decode a file:
```sh
./base64 -d encoded.b64 > decoded.bin
```

Decode with garbage tolerance:
```sh
echo "SGVs!!!bG8=" | ./base64 -di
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
- Differential tests against GNU `base64` (when available)

## Implementation Notes

- The encoder outputs a final newline after the encoded data
- The decoder accepts and ignores whitespace (space, tab, newline, carriage return)
- Invalid characters cause an error unless `--ignore-garbage` is specified
- Missing padding is tolerated during decoding (like GNU `base64`)
- Only one input file is accepted (use `-` for stdin)

## Compatibility

This implementation aims to be compatible with GNU coreutils `base64`. The
`--version` output identifies it as a Vaca implementation.

## RFC 4648 Compliance

The standard base64 alphabet from RFC 4648 Section 4:
```
ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/
```

Padding character: `=`

Test vectors from RFC 4648:
| Input | Output |
|-------|--------|
| (empty) | (empty) |
| f | Zg== |
| fo | Zm8= |
| foo | Zm9v |
| foob | Zm9vYg== |
| fooba | Zm9vYmE= |
| foobar | Zm9vYmFy |
