#!/usr/bin/env python3
"""Tests for the Vaca wc implementation.

The first group checks fixed expectations without relying on another wc.
If a GNU wc is available, a deterministic differential corpus also compares
stdout, stderr, and exit status against it.
"""

import os
import random
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OURS = os.path.abspath(os.environ.get("WC", os.path.join(ROOT, "wc")))
GNU = shutil.which("wc")
if GNU and OURS == GNU:
    GNU = None

passed = 0
failed = 0


def run(command, args, input_data=None, env=None):
    proc = subprocess.run(
        [command] + args,
        input=input_data,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        env=env,
    )
    return proc.returncode, proc.stdout, proc.stderr


def fail(label, expected, actual):
    global failed
    failed += 1
    print("FAIL:", label)
    print("  expected:", expected)
    print("  actual:  ", actual)


def expect(label, args, expected, input_data=None, env=None):
    global passed
    actual = run(OURS, args, input_data=input_data, env=env)
    if actual == expected:
        passed += 1
    else:
        fail(label, expected, actual)


def expect_diff(label, args, input_data=None, env=None):
    global passed
    ours = run(OURS, args, input_data=input_data, env=env)
    theirs = run(GNU, args, input_data=input_data, env=env)
    if ours == theirs:
        passed += 1
    else:
        fail(label, theirs, ours)


def main():
    global passed
    if not os.path.exists(OURS):
        print("missing wc binary:", OURS, file=sys.stderr)
        return 2

    with tempfile.TemporaryDirectory(prefix="vacawc-test-") as work:
        a = os.path.join(work, "a")
        b = os.path.join(work, "b")
        empty = os.path.join(work, "empty")
        with open(a, "wb") as f:
            f.write(b"a b\n")
        with open(b, "wb") as f:
            f.write(b"hello world\nsecond line\n")
        with open(empty, "wb") as f:
            f.write(b"")

        # Basic counts, multiple files, totals, and width alignment.
        expect("single default", [a], (0, b"1 2 4 " + a.encode() + b"\n", b""))
        expect(
            "two files plus empty",
            [a, b, empty],
            (
                0,
                b" 1  2  4 " + a.encode() + b"\n"
                b" 2  4 24 " + b.encode() + b"\n"
                b" 0  0  0 " + empty.encode() + b"\n"
                b" 3  6 28 total\n",
                b"",
            ),
        )
        expect("flags -lwmcL", ["-lwmcL", a], (0, b"1 2 4 4 3 " + a.encode() + b"\n", b""))
        expect("option order and grouping", [a, "-wlc", b], (0, b" 1  2  4 " + a.encode() + b"\n 2  4 24 " + b.encode() + b"\n 3  6 28 total\n", b""))
        expect("only bytes", ["-c", a, b], (0, b" 4 " + a.encode() + b"\n24 " + b.encode() + b"\n28 total\n", b""))
        expect("long options", ["--lines", "--words", a], (0, b"1 2 " + a.encode() + b"\n", b""))

        # Standard input: a pipe uses the non-regular-file width of seven
        # unless only one count is selected.
        expect("stdin pipe default", [], (0, b"      1       2       4\n", b""), input_data=b"a b\n")
        expect("stdin pipe dash", ["-lw", "-"], (0, b"      1       2 -\n", b""), input_data=b"a b\n")
        expect("stdin pipe single count", ["-l"], (0, b"1\n", b""), input_data=b"a b\n")

        # Totals modes.
        expect("total always", ["--total=always", a], (0, b"1 2 4 " + a.encode() + b"\n1 2 4 total\n", b""))
        expect("total only", ["--total=only", a, b], (0, b"3 6 28\n", b""))
        expect("total never", ["--total=never", a, b], (0, b" 1  2  4 " + a.encode() + b"\n 2  4 24 " + b.encode() + b"\n", b""))
        expect("total abbreviation", ["--total=al", a], (0, b"1 2 4 " + a.encode() + b"\n1 2 4 total\n", b""))

        # Errors and exit status.
        missing = os.path.join(work, "missing")
        expect("missing file", [missing], (1, b"", b"wc: " + missing.encode() + b": No such file or directory\n"))
        expect(
            "missing plus existing",
            [missing, a],
            (1, b"1 2 4 " + a.encode() + b"\n1 2 4 total\n", b"wc: " + missing.encode() + b": No such file or directory\n"),
        )
        expect("empty operand", [""], (1, b"", b"wc: invalid zero-length file name\n"))
        bad_short = run(OURS, ["-x"])
        if bad_short[0] == 1 and b"invalid option" in bad_short[2]:
            passed += 1
        else:
            fail("invalid option", (1, b"...invalid option...", b""), bad_short)

        directory = os.path.join(work, "dir")
        os.mkdir(directory)
        expect(
            "directory",
            [directory],
            (1, b"      0       0       0 " + directory.encode() + b"\n", b"wc: " + directory.encode() + b": Is a directory\n"),
        )

        # UTF-8 characters, invalid bytes, tabs, and non-breaking spaces.
        utf8 = os.path.join(work, "utf8")
        with open(utf8, "wb") as f:
            f.write("café 你好 😀\n".encode())
        expect("utf8 counts", ["-lwmcL", utf8], (0, b" 1  3 10 18 12 " + utf8.encode() + b"\n", b""))

        invalid = os.path.join(work, "invalid")
        with open(invalid, "wb") as f:
            f.write(b"a \xff b\n")
        expect("invalid byte counts", ["-lwmcL", invalid], (0, b"1 2 5 6 4 " + invalid.encode() + b"\n", b""))

        tabs = os.path.join(work, "tabs")
        with open(tabs, "wb") as f:
            f.write(b"ab\tcd\n")
        expect("tab display width", ["-L", tabs], (0, b"10 " + tabs.encode() + b"\n", b""))

        nbsp = os.path.join(work, "nbsp")
        with open(nbsp, "wb") as f:
            f.write("a\u00a0b c\u2007d\n".encode())
        expect("unicode non-breaking spaces", ["-lwmcL", nbsp], (0, b" 1  4  8 11  7 " + nbsp.encode() + b"\n", b""))

        # A multibyte character and an invalid prefix that cross the 64 KiB
        # Vaca read buffer boundary.
        boundary = os.path.join(work, "boundary")
        with open(boundary, "wb") as f:
            f.write(b"x" * 65535 + "é你😀".encode() + b" tail\n")
        expect("boundary utf8", ["-lwmcL", boundary], (0, b"    1     2 65544 65550 65545 " + boundary.encode() + b"\n", b""))

        # --files0-from: regular list, empty list, empty token, and stdin list.
        file_list = os.path.join(work, "list")
        with open(file_list, "wb") as f:
            f.write(a.encode() + b"\0" + b.encode() + b"\0")
        expect(
            "files0-from list",
            ["--files0-from=" + file_list],
            (
                0,
                b" 1  2  4 " + a.encode() + b"\n 2  4 24 " + b.encode() + b"\n 3  6 28 total\n",
                b"",
            ),
        )
        empty_list = os.path.join(work, "empty-list")
        with open(empty_list, "wb") as f:
            f.write(b"")
        expect("files0-from empty list", ["--files0-from=" + empty_list], (0, b"", b""))
        bad_list = os.path.join(work, "bad-list")
        with open(bad_list, "wb") as f:
            f.write(b"\0")
        expect(
            "files0-from empty token",
            ["--files0-from=" + bad_list],
            (1, b"", b"wc: " + bad_list.encode() + b":1: invalid zero-length file name\n"),
        )
        expect(
            "files0-from stdin pipe",
            ["-l", "--files0-from=-"],
            (0, b"1 " + a.encode() + b"\n2 " + b.encode() + b"\n3 total\n", b""),
            input_data=a.encode() + b"\0" + b.encode() + b"\0",
        )
        expect(
            "files0-from extra operand",
            ["--files0-from=" + file_list, a],
            (1, b"", b"wc: extra operand '" + a.encode() + b"'\nfile operands cannot be combined with --files0-from\nTry 'wc --help' for more information.\n"),
        )

        # Help/version conventions.
        help_result = run(OURS, ["--help"])
        if help_result[0] == 0 and help_result[1].startswith(b"Usage: wc [OPTION]...") and help_result[2] == b"":
            passed += 1
        else:
            fail("help", "status 0 and usage text", help_result)
        version_result = run(OURS, ["--version"])
        if version_result[0] == 0 and version_result[1].startswith(b"wc (") and version_result[2] == b"":
            passed += 1
        else:
            fail("version", "status 0 and version text", version_result)

        # C locale treats -m as byte count and non-ASCII bytes as unprintable.
        c_env = os.environ.copy()
        c_env["LC_ALL"] = "C"
        expect("C locale", ["-lwmcL", utf8], (0, b" 1  1 18 18  5 " + utf8.encode() + b"\n", b""), env=c_env)

        # Deterministic differential corpus against GNU wc when available.
        if GNU and b"GNU coreutils" in run(GNU, ["--version"])[1]:
            rng = random.Random(20261219)
            alphabet = [
                b"a", b"b", b"word", b" ", b"\t", b"\n", b"\r", b"\f", b"\v",
                b"\x00", b"\x01", b"\x7f", b"caf\xc3\xa9", "你".encode(),
                "😀".encode(), "\u0301".encode(), "\u00a0".encode(),
                "\u2007".encode(), "\u202f".encode(), "\u2060".encode(),
                b"\xff", b"\xe2\x82", b"\xe0\x80\x80", b"\xed\xa0\x80",
            ]
            corpus_dir = os.path.join(work, "corpus")
            os.mkdir(corpus_dir)
            paths = []
            for index in range(40):
                path = os.path.join(corpus_dir, "f%02d" % index)
                data = b"".join(rng.choice(alphabet) for _ in range(rng.randrange(0, 120)))
                with open(path, "wb") as f:
                    f.write(data)
                paths.append(path)
            option_sets = [[], ["-l"], ["-w"], ["-c"], ["-m"], ["-L"], ["-lwmcL"], ["--total=only", "-lwm"], ["--total=always", "-m"]]
            for option_set in option_sets:
                for path in paths:
                    expect_diff("gnu " + " ".join(option_set) + " " + os.path.basename(path), option_set + [path])
                expect_diff("gnu totals " + " ".join(option_set), option_set + paths[:6])
                expect_diff("gnu stdin " + " ".join(option_set), option_set + ["-"], input_data=open(paths[0], "rb").read())
            for locale in ["C", "C.UTF-8"]:
                env = os.environ.copy()
                env["LC_ALL"] = locale
                for path in paths[:10]:
                    expect_diff("gnu locale " + locale, ["-lwmcL", path], env=env)

    print("passed:", passed, "failed:", failed)
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
