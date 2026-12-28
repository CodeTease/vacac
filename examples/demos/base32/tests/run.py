#!/usr/bin/env python3
"""Tests for the Vaca base32 implementation.

The first group checks fixed expectations without relying on another base32.
When a GNU base32 is available, differential tests compare stdout, stderr,
and exit status against it (except for --help/--version wording, which
intentionally identifies this implementation as Vaca).
"""

import os
import random
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OURS = os.path.abspath(os.environ.get("BASE32", os.path.join(ROOT, "base32")))
GNU = shutil.which("base32")
if GNU and os.path.realpath(GNU) == os.path.realpath(OURS):
    GNU = None

passed = 0
failed = 0

C_ENV = os.environ.copy()
C_ENV["LC_ALL"] = "C"


def run(program, args, input_data=None, env=None, argv0="base32"):
    if env is None:
        env = C_ENV
    proc = subprocess.run(
        [argv0] + args,
        executable=program,
        input=input_data,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )
    return proc.returncode, proc.stdout, proc.stderr


def run_ours(args, input_data=None, env=None):
    return run(OURS, args, input_data=input_data, env=env)


def run_gnu(args, input_data=None, env=None):
    return run(GNU, args, input_data=input_data, env=env)


def fail(label, expected, actual):
    global failed
    failed += 1
    print("FAIL:", label)
    print("  expected:", expected)
    print("  actual:  ", actual)


def expect(label, args, expected, input_data=None, env=None):
    global passed
    actual = run_ours(args, input_data=input_data, env=env)
    if actual == expected:
        passed += 1
    else:
        fail(label, expected, actual)


def expect_diff(label, args, input_data=None, env=None):
    global passed
    if GNU is None:
        return
    ours = run_ours(args, input_data=input_data, env=env)
    theirs = run_gnu(args, input_data=input_data, env=env)
    if ours == theirs:
        passed += 1
    else:
        fail(label + " (diff with GNU)", theirs, ours)


# ===========================================================================
# Fixed-expectation tests
# ===========================================================================

def test_encode_empty():
    # Empty input produces no output (not even a newline)
    expect("encode empty", [], (0, b"", b""), input_data=b"")


def test_encode_simple():
    # "Hello" -> "JBSWY3DP"
    expect("encode 'Hello'", [], (0, b"JBSWY3DP\n", b""), input_data=b"Hello")


def test_encode_padding_1():
    # "f" -> "MY======" (1 byte -> 2 chars + 6 padding)
    expect("encode 'f'", [], (0, b"MY======\n", b""), input_data=b"f")


def test_encode_padding_2():
    # "fo" -> "MZXQ====" (2 bytes -> 4 chars + 4 padding)
    expect("encode 'fo'", [], (0, b"MZXQ====\n", b""), input_data=b"fo")


def test_encode_padding_3():
    # "foo" -> "MZXW6===" (3 bytes -> 5 chars + 3 padding)
    expect("encode 'foo'", [], (0, b"MZXW6===\n", b""), input_data=b"foo")


def test_encode_padding_4():
    # "foob" -> "MZXW6YQ=" (4 bytes -> 7 chars + 1 padding)
    expect("encode 'foob'", [], (0, b"MZXW6YQ=\n", b""), input_data=b"foob")


def test_encode_no_padding():
    # "fooba" -> "MZXW6YTB" (5 bytes -> 8 chars, no padding)
    expect("encode 'fooba'", [], (0, b"MZXW6YTB\n", b""), input_data=b"fooba")


def test_encode_all_bytes():
    # Test encoding bytes 0-255
    data = bytes(range(256))
    result = run_ours([], input_data=data)
    if result[0] != 0:
        fail("encode all bytes", "exit 0", result)
        return
    # Verify by decoding
    decoded = run_ours(["-d"], input_data=result[1].replace(b"\n", b""))
    if decoded[1] == data:
        global passed
        passed += 1
    else:
        fail("encode all bytes roundtrip", data, decoded[1])


def test_decode_simple():
    expect("decode 'JBSWY3DP'", ["-d"], (0, b"Hello", b""), input_data=b"JBSWY3DP")


def test_decode_with_newlines():
    expect("decode with newlines", ["-d"], (0, b"Hello", b""), input_data=b"JBSW\nY3DP\n")


def test_decode_padding_1():
    expect("decode 'MY======'", ["-d"], (0, b"f", b""), input_data=b"MY======")


def test_decode_padding_2():
    expect("decode 'MZXQ===='", ["-d"], (0, b"fo", b""), input_data=b"MZXQ====")


def test_decode_padding_3():
    expect("decode 'MZXW6==='", ["-d"], (0, b"foo", b""), input_data=b"MZXW6===")


def test_decode_padding_4():
    expect("decode 'MZXW6YQ='", ["-d"], (0, b"foob", b""), input_data=b"MZXW6YQ=")


def test_decode_no_padding_group():
    expect("decode 'MZXW6YTB'", ["-d"], (0, b"fooba", b""), input_data=b"MZXW6YTB")


def test_decode_invalid():
    # Invalid character should fail with the GNU message
    result = run_ours(["-d"], input_data=b"!!!!")
    if result[0] != 0 and result[2] == b"base32: invalid input\n":
        global passed
        passed += 1
    else:
        fail("decode invalid", "non-zero exit with message", result)


def test_decode_lowercase_rejected():
    # The base32 alphabet is uppercase A-Z and 2-7 only
    result = run_ours(["-d"], input_data=b"jbswy3dp")
    if result[0] != 0 and result[2] == b"base32: invalid input\n":
        global passed
        passed += 1
    else:
        fail("decode lowercase rejected", "non-zero exit with message", result)


def test_decode_ignore_garbage():
    # With -i, invalid characters are skipped
    expect("decode ignore garbage", ["-d", "-i"], (0, b"Hello", b""), input_data=b"J!B@S#W$Y%3^D&P")


def test_decode_bad_padding_structure():
    # Six data characters before padding is not a valid group
    result = run_ours(["-d"], input_data=b"AAAAAA==")
    if result[0] != 0:
        global passed
        passed += 1
    else:
        fail("decode bad padding structure", "non-zero exit", result)


def test_wrap_default():
    # Default wrap is 76
    data = b"A" * 60  # Will produce 96 base32 chars
    result = run_ours([], input_data=data)
    lines = result[1].rstrip(b"\n").split(b"\n")
    if len(lines) >= 2 and len(lines[0]) == 76:
        global passed
        passed += 1
    else:
        fail("wrap default", "76-char lines", result[1])


def test_wrap_zero():
    # -w0 disables wrapping
    data = b"A" * 60
    result = run_ours(["-w0"], input_data=data)
    if result[1].endswith(b"\n") is False and b"\n" not in result[1]:
        global passed
        passed += 1
    else:
        fail("wrap zero", "single unwrapped line", result[1])


def test_wrap_custom():
    # -w10 wraps at 10
    data = b"A" * 15  # Will produce 24 base32 chars
    result = run_ours(["-w10"], input_data=data)
    lines = result[1].rstrip(b"\n").split(b"\n")
    if len(lines) == 3 and len(lines[0]) == 10 and len(lines[1]) == 10:
        global passed
        passed += 1
    else:
        fail("wrap custom", "10-char lines", (lines, result[1]))


def test_help():
    result = run_ours(["--help"])
    if result[0] == 0 and b"Usage:" in result[1]:
        global passed
        passed += 1
    else:
        fail("--help", "exit 0 with Usage:", result)


def test_version():
    result = run_ours(["--version"])
    if result[0] == 0 and b"Vaca" in result[1]:
        global passed
        passed += 1
    else:
        fail("--version", "exit 0 with Vaca", result)


def test_extra_operand():
    result = run_ours(["file1", "file2"])
    if result[0] != 0 and b"extra operand" in result[2]:
        global passed
        passed += 1
    else:
        fail("extra operand error", "error message", result)


def test_missing_file():
    result = run_ours(["/nonexistent-base32-input"])
    if result[0] != 0 and b"No such file" in result[2]:
        global passed
        passed += 1
    else:
        fail("missing file error", "error message", result)


def test_file_input():
    # Test reading from file
    with tempfile.NamedTemporaryFile(delete=False) as f:
        f.write(b"test data")
        f.flush()
        try:
            result = run_ours([f.name])
            expected = run_ours([], input_data=b"test data")
            if result == expected:
                global passed
                passed += 1
            else:
                fail("file input", expected, result)
        finally:
            os.unlink(f.name)


def test_stdin_dash():
    # "-" means stdin
    expect("stdin dash", ["-"], (0, b"ORSXG5A=\n", b""), input_data=b"test")


def test_rfc4648_vectors():
    """Test vectors from RFC 4648 section 10"""
    global passed
    vectors = [
        (b"", b""),
        (b"f", b"MY======\n"),
        (b"fo", b"MZXQ====\n"),
        (b"foo", b"MZXW6===\n"),
        (b"foob", b"MZXW6YQ=\n"),
        (b"fooba", b"MZXW6YTB\n"),
        (b"foobar", b"MZXW6YTBOI======\n"),
    ]
    for plain, encoded in vectors:
        result = run_ours([], input_data=plain)
        if result == (0, encoded, b""):
            passed += 1
        else:
            fail(f"RFC4648 encode {plain!r}", (0, encoded, b""), result)

        # Also test decode
        result = run_ours(["-d"], input_data=encoded.rstrip(b"\n"))
        if result == (0, plain, b""):
            passed += 1
        else:
            fail(f"RFC4648 decode {encoded.rstrip(chr(10).encode())!r}", (0, plain, b""), result)


# ===========================================================================
# Differential tests against GNU base32
# ===========================================================================

def diff_tests():
    if GNU is None:
        print("(GNU base32 not found, skipping differential tests)")
        return

    # Basic encoding
    expect_diff("diff encode empty", [], input_data=b"")
    expect_diff("diff encode hello", [], input_data=b"Hello, World!")
    expect_diff("diff encode binary", [], input_data=bytes(range(256)))
    expect_diff("diff encode random", [], input_data=bytes(random.Random(1).randbytes(500)))

    # Decoding
    expect_diff("diff decode simple", ["-d"], input_data=b"JBSWY3DP")
    expect_diff("diff decode padded", ["-d"], input_data=b"MZXW6YTBOI======")
    expect_diff("diff decode multiline", ["-d"], input_data=b"JBSW\nY3DP\nJBSW\nY3DP\n")
    expect_diff("diff decode empty", ["-d"], input_data=b"")

    # Wrap options
    data = b"A" * 100
    expect_diff("diff wrap 0", ["-w0"], input_data=data)
    expect_diff("diff wrap 20", ["-w20"], input_data=data)
    expect_diff("diff wrap 76", ["-w76"], input_data=data)
    expect_diff("diff wrap 1", ["-w1"], input_data=b"hi")

    # Error cases
    expect_diff("diff invalid base32", ["-d"], input_data=b"not!valid@base32")
    expect_diff("diff lowercase rejected", ["-d"], input_data=b"jbswy3dp")
    expect_diff("diff ignore garbage", ["-d", "-i"], input_data=b"JBS!!!WY3DP")
    expect_diff("diff bad padding", ["-d"], input_data=b"AAAAAA==")
    expect_diff("diff short group", ["-d"], input_data=b"MZXW6YTB MZXW6YT")
    expect_diff("diff pad inside", ["-d"], input_data=b"MZXW=6YTB")
    expect_diff("diff garbage without -i", ["-d"], input_data=b"JBS WY3DP")
    expect_diff("diff garbage with -i", ["-d", "-i"], input_data=b"JBS WY3DP")

    # Options
    expect_diff("diff -i without -d", ["-i"], input_data=b"hi")
    expect_diff("diff abbreviation", ["--dec"], input_data=b"JBSWY3DP")
    expect_diff("diff cluster", ["-diw10"], input_data=b"hi")
    expect_diff("diff wrap bad", ["-w", "abc"], input_data=b"hi")
    expect_diff("diff unknown option", ["--bogus"], input_data=b"hi")
    expect_diff("diff missing wrap arg", ["--wrap"], input_data=b"hi")

    # Random data
    random.seed(42)
    for i in range(5):
        data = bytes(random.randint(0, 255) for _ in range(random.randint(1, 200)))
        expect_diff(f"diff random {i}", [], input_data=data)

        # Encode with GNU, decode with both
        encoded = subprocess.run([GNU], input=data, capture_output=True).stdout
        expect_diff(f"diff random decode {i}", ["-d"], input_data=encoded)


# ===========================================================================
# Main
# ===========================================================================

def main():
    # Fixed tests
    test_encode_empty()
    test_encode_simple()
    test_encode_padding_1()
    test_encode_padding_2()
    test_encode_padding_3()
    test_encode_padding_4()
    test_encode_no_padding()
    test_encode_all_bytes()
    test_decode_simple()
    test_decode_with_newlines()
    test_decode_padding_1()
    test_decode_padding_2()
    test_decode_padding_3()
    test_decode_padding_4()
    test_decode_no_padding_group()
    test_decode_invalid()
    test_decode_lowercase_rejected()
    test_decode_ignore_garbage()
    test_decode_bad_padding_structure()
    test_wrap_default()
    test_wrap_zero()
    test_wrap_custom()
    test_help()
    test_version()
    test_extra_operand()
    test_missing_file()
    test_file_input()
    test_stdin_dash()
    test_rfc4648_vectors()

    # Differential tests
    diff_tests()

    print(f"\n{passed} passed, {failed} failed")
    sys.exit(0 if failed == 0 else 1)


if __name__ == "__main__":
    main()
