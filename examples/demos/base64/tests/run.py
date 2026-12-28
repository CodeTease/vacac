#!/usr/bin/env python3
"""Tests for the Vaca base64 implementation.

The first group checks fixed expectations without relying on another base64.
When a GNU base64 is available, differential tests compare stdout, stderr,
and exit status against it (except for --version, which intentionally
identifies this implementation as Vaca).
"""

import os
import random
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OURS = os.path.abspath(os.environ.get("BASE64", os.path.join(ROOT, "base64")))
GNU = shutil.which("base64")
if GNU and os.path.realpath(GNU) == os.path.realpath(OURS):
    GNU = None

passed = 0
failed = 0

C_ENV = os.environ.copy()
C_ENV["LC_ALL"] = "C"


def run(program, args, input_data=None, env=None, argv0="base64"):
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
    # "Hello" -> "SGVsbG8="
    expect("encode 'Hello'", [], (0, b"SGVsbG8=\n", b""), input_data=b"Hello")


def test_encode_padding_1():
    # "He" -> "SGU=" (2 bytes -> 3 chars + 1 padding)
    expect("encode 'He'", [], (0, b"SGU=\n", b""), input_data=b"He")


def test_encode_padding_2():
    # "H" -> "SA==" (1 byte -> 2 chars + 2 padding)
    expect("encode 'H'", [], (0, b"SA==\n", b""), input_data=b"H")


def test_encode_no_padding():
    # "abc" -> "YWJj" (3 bytes -> 4 chars, no padding)
    expect("encode 'abc'", [], (0, b"YWJj\n", b""), input_data=b"abc")


def test_encode_all_bytes():
    # Test encoding bytes 0-255
    data = bytes(range(256))
    result = run_ours([], input_data=data)
    if result[0] != 0:
        fail("encode all bytes", "exit 0", result)
        return
    # Verify by decoding
    decoded = run_ours(["-d"], input_data=result[1].strip())
    if decoded[1] == data:
        global passed
        passed += 1
    else:
        fail("encode all bytes roundtrip", data, decoded[1])


def test_decode_simple():
    expect("decode 'SGVsbG8='", ["-d"], (0, b"Hello", b""), input_data=b"SGVsbG8=")


def test_decode_with_newlines():
    expect("decode with newlines", ["-d"], (0, b"Hello", b""), input_data=b"SGVs\nbG8=\n")


def test_decode_padding_1():
    expect("decode 'SGU='", ["-d"], (0, b"He", b""), input_data=b"SGU=")


def test_decode_padding_2():
    expect("decode 'SA=='", ["-d"], (0, b"H", b""), input_data=b"SA==")


def test_decode_no_padding():
    # GNU base64 accepts missing padding
    expect("decode no padding", ["-d"], (0, b"abc", b""), input_data=b"YWJj")


def test_decode_invalid():
    # Invalid character should fail
    result = run_ours(["-d"], input_data=b"!!!!")
    if result[0] != 0:
        global passed
        passed += 1
    else:
        fail("decode invalid", "non-zero exit", result)


def test_decode_ignore_garbage():
    # With -i, invalid characters should be ignored
    expect("decode ignore garbage", ["-d", "-i"], (0, b"Hello", b""), input_data=b"S!G@V#s$b%G^8&=*")


def test_wrap_default():
    # Default wrap is 76
    data = b"A" * 60  # Will produce 80 base64 chars
    result = run_ours([], input_data=data)
    lines = result[1].strip().split(b"\n")
    if len(lines) >= 2 and len(lines[0]) == 76:
        global passed
        passed += 1
    else:
        fail("wrap default", "76-char lines", result[1])


def test_wrap_zero():
    # -w0 disables wrapping
    data = b"A" * 60
    result = run_ours(["-w0"], input_data=data)
    lines = result[1].strip().split(b"\n")
    if len(lines) == 1:
        global passed
        passed += 1
    else:
        fail("wrap zero", "single line", result[1])


def test_wrap_custom():
    # -w10 wraps at 10
    data = b"A" * 15  # Will produce 20 base64 chars
    result = run_ours(["-w10"], input_data=data)
    lines = result[1].strip().split(b"\n")
    if len(lines) == 2 and len(lines[0]) == 10:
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


def test_ignore_garbage_encode_error():
    # -i without -d should fail
    result = run_ours(["-i"], input_data=b"test")
    if result[0] != 0:
        global passed
        passed += 1
    else:
        fail("-i without -d", "non-zero exit", result)


def test_extra_operand():
    result = run_ours(["file1", "file2"])
    if result[0] != 0 and b"extra operand" in result[2]:
        global passed
        passed += 1
    else:
        fail("extra operand error", "error message", result)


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
    expect("stdin dash", ["-"], (0, b"dGVzdA==\n", b""), input_data=b"test")


def test_rfc4648_vectors():
    """Test vectors from RFC 4648"""
    global passed
    vectors = [
        (b"", b""),  # Empty input produces no output
        (b"f", b"Zg==\n"),
        (b"fo", b"Zm8=\n"),
        (b"foo", b"Zm9v\n"),
        (b"foob", b"Zm9vYg==\n"),
        (b"fooba", b"Zm9vYmE=\n"),
        (b"foobar", b"Zm9vYmFy\n"),
    ]
    for plain, encoded in vectors:
        result = run_ours([], input_data=plain)
        if result == (0, encoded, b""):
            passed += 1
        else:
            fail(f"RFC4648 encode {plain!r}", (0, encoded, b""), result)
        
        # Also test decode
        result = run_ours(["-d"], input_data=encoded.strip())
        if result == (0, plain, b""):
            passed += 1
        else:
            fail(f"RFC4648 decode {encoded.strip()!r}", (0, plain, b""), result)


# ===========================================================================
# Differential tests against GNU base64
# ===========================================================================

def diff_tests():
    if GNU is None:
        print("(GNU base64 not found, skipping differential tests)")
        return

    # Basic encoding
    expect_diff("diff encode empty", [], input_data=b"")
    expect_diff("diff encode hello", [], input_data=b"Hello, World!")
    expect_diff("diff encode binary", [], input_data=bytes(range(256)))
    
    # Decoding
    expect_diff("diff decode simple", ["-d"], input_data=b"SGVsbG8sIFdvcmxkIQ==")
    expect_diff("diff decode multiline", ["-d"], input_data=b"SGVs\nbG8s\nIFdv\ncmxk\nIQ==\n")
    
    # Wrap options
    expect_diff("diff wrap 0", ["-w0"], input_data=b"A" * 100)
    expect_diff("diff wrap 20", ["-w20"], input_data=b"A" * 100)
    expect_diff("diff wrap 76", ["-w76"], input_data=b"A" * 100)
    
    # Error cases
    expect_diff("diff invalid base64", ["-d"], input_data=b"not!valid@base64")
    expect_diff("diff ignore garbage", ["-d", "-i"], input_data=b"SGVs!!!bG8=")
    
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
    test_encode_no_padding()
    test_encode_all_bytes()
    test_decode_simple()
    test_decode_with_newlines()
    test_decode_padding_1()
    test_decode_padding_2()
    test_decode_no_padding()
    test_decode_invalid()
    test_decode_ignore_garbage()
    test_wrap_default()
    test_wrap_zero()
    test_wrap_custom()
    test_help()
    test_version()
    test_ignore_garbage_encode_error()
    test_extra_operand()
    test_file_input()
    test_stdin_dash()
    test_rfc4648_vectors()
    
    # Differential tests
    diff_tests()
    
    print(f"\n{passed} passed, {failed} failed")
    sys.exit(0 if failed == 0 else 1)


if __name__ == "__main__":
    main()
