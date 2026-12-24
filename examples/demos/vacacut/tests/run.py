#!/usr/bin/env python3
"""Tests for the Vaca cut implementation.

The first group checks fixed expectations without relying on another cut.
When a GNU cut is available, deterministic differential tests compare stdout,
stderr, and exit status against it as well (except for --version, which
intentionally identifies this implementation as Vaca).
"""

import os
import random
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OURS = os.path.abspath(os.environ.get("CUT", os.path.join(ROOT, "cut")))
GNU = shutil.which("cut")
if GNU and os.path.realpath(GNU) == os.path.realpath(OURS):
    GNU = None

passed = 0
failed = 0


C_ENV = os.environ.copy()
C_ENV["LC_ALL"] = "C"


def run(program, args, input_data=None, env=None, argv0="cut"):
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


def run_raw(program, args, input_data=None, env=None):
    if env is None:
        env = C_ENV
    return run(os.fsencode(program), args, input_data=input_data, env=env, argv0=b"cut")


def run_ours_raw(args, input_data=None, env=None):
    return run_raw(OURS, args, input_data=input_data, env=env)


def run_gnu_raw(args, input_data=None, env=None):
    return run_raw(GNU, args, input_data=input_data, env=env)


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
    ours = run_ours(args, input_data=input_data, env=env)
    theirs = run_gnu(args, input_data=input_data, env=env)
    if ours == theirs:
        passed += 1
    else:
        fail(label, theirs, ours)


def expect_diff_raw(label, args, input_data=None, env=None):
    global passed
    ours = run_ours_raw(args, input_data=input_data, env=env)
    theirs = run_gnu_raw(args, input_data=input_data, env=env)
    if ours == theirs:
        passed += 1
    else:
        fail(label, theirs, ours)


def try_help_error(message):
    return (1, b"", b"cut: " + message + b"\nTry 'cut --help' for more information.\n")


def main():
    global passed
    if not os.path.exists(OURS):
        print("missing cut binary:", OURS, file=sys.stderr)
        return 2

    # ------------------------------------------------------------------
    # Fixed expectations: byte and character selection
    # ------------------------------------------------------------------
    expect("bytes single", ["-b", "2"], (0, b"b\n", b""), input_data=b"abc\n")
    expect("bytes list and ranges", ["-b", "1,3-4"], (0, b"acd\n", b""), input_data=b"abcdef\n")
    expect("bytes reorder overlap once", ["-b", "4,1-3,2-5,3-3"], (0, b"abcde\n", b""), input_data=b"abcdef\n")
    expect("bytes open ranges", ["-b", "-2,5-"], (0, b"abef\n", b""), input_data=b"abcdef\n")
    expect("bytes adjacent ranges keep delimiter boundaries",
           ["-b", "1-2,3-4", "--output-delimiter=:"], (0, b"ab:cd\n", b""), input_data=b"abcdef\n")
    expect("bytes overlap merges ranges",
           ["-b", "1-2,2-3", "--output-delimiter=:"], (0, b"abc\n", b""), input_data=b"abcdef\n")
    expect("bytes output delimiter", ["-b", "1-2,4-5", "--output-delimiter=XX"],
           (0, b"abXXde\n", b""), input_data=b"abcdef\n")
    expect("bytes empty output delimiter is NUL", ["-b", "1,3-4", "--output-delimiter="],
           (0, b"a\x00cd\n", b""), input_data=b"abcdef\n")
    expect("bytes default output delimiter is not inserted",
           ["-b", "1,3"], (0, b"ac\n", b""), input_data=b"abcdef\n")
    expect("bytes complement", ["-b", "2-3", "--complement"],
           (0, b"adef\n", b""), input_data=b"abcdef\n")
    expect("bytes complement ranges with delimiter",
           ["-b", "2,4-5", "--complement", "--output-delimiter=:"],
           (0, b"a:c:f\n", b""), input_data=b"abcdef\n")
    expect("bytes complement of everything keeps record delimiters",
           ["-b", "1-", "--complement"], (0, b"\n\n", b""), input_data=b"abc\ndef")
    expect("bytes missing final newline", ["-b", "1,3"], (0, b"ac\n", b""), input_data=b"abc")
    expect("bytes empty input", ["-b", "1-3"], (0, b"", b""), input_data=b"")
    expect("bytes blank lines", ["-b", "2"], (0, b"\n\nc\n", b""), input_data=b"a\n\nbc\n")
    expect("bytes large positions", ["-b", "100-200"], (0, b"\n", b""), input_data=b"abc\n")
    expect("bytes uint64 positions accepted", ["-b", "18446744073709551614"],
           (0, b"\n", b""), input_data=b"abc\n")
    expect("characters select bytes", ["-c", "2-4"], (0, b"bcd\n", b""), input_data=b"abcdef\n")
    expect("characters multibyte follow GNU byte semantics", ["-c", "2-4"],
           (0, "éb\n".encode(), b""), input_data="aébc\n".encode())
    expect("list blank separators", ["-b", "1\t3 5"], (0, b"ace\n", b""), input_data=b"abcdef\n")
    expect("options permute around operands", ["-", "-b", "1,3"],
           (0, b"ac\n", b""), input_data=b"abcd\n")
    expect("short cluster and ignored -n", ["-nb", "2"], (0, b"b\n", b""), input_data=b"abc\n")

    # ------------------------------------------------------------------
    # Fixed expectations: field selection
    # ------------------------------------------------------------------
    expect("fields default tab", ["-f", "1,3"], (0, b"a\tc\n", b""), input_data=b"a\tb\tc\n")
    expect("fields colon", ["-f", "1,3", "-d", ":"], (0, b"a:c\n", b""), input_data=b"a:b:c\n")
    expect("fields reordered list still input order", ["-f", "4,2,2-3", "-d", ":"],
           (0, b"b:c:d\n", b""), input_data=b"a:b:c:d:e\n")
    expect("fields open range", ["-f", "3-", "-d", ":"], (0, b"c:d\n", b""), input_data=b"a:b:c:d\n")
    expect("fields output delimiter", ["-f", "1,3", "-d", ":", "--output-delimiter=, "],
           (0, b"a, c\n", b""), input_data=b"a:b:c\n")
    expect("fields empty output delimiter is NUL", ["-f", "1,3", "-d", ":", "--output-delimiter="],
           (0, b"a\x00c\n", b""), input_data=b"a:b:c\n")
    expect("fields empty values", ["-f", "1-3", "-d", ":", "--output-delimiter=|"],
           (0, b"a||b\n", b""), input_data=b"a::b\n")
    expect("fields leading trailing empty", ["-f", "1,2,3,4", "-d", ":", "--output-delimiter=|"],
           (0, b"|a|b|\n", b""), input_data=b":a:b:\n")
    expect("fields trailing delimiter creates empty field",
           ["-f", "3", "-d", ":", "--output-delimiter=|"], (0, b"\n", b""), input_data=b"a:b:\n")
    expect("fields non-delimited line printed verbatim", ["-f", "2", "-d", ":"],
           (0, b"plain line\n", b""), input_data=b"plain line\n")
    expect("fields non-delimited word printed verbatim", ["-f", "2", "-d", ":"],
           (0, b"plain\n", b""), input_data=b"plain")
    expect("fields -s suppresses non-delimited lines", ["-f", "2", "-d", ":", "-s"],
           (0, b"", b""), input_data=b"plain line\n")
    expect("fields -s keeps delimited empty line", ["-f", "1", "-d", ":", "-s"],
           (0, b"\n", b""), input_data=b":\n")
    expect("fields complement", ["-f", "2", "-d", ":", "--complement"],
           (0, b"a:c\n", b""), input_data=b"a:b:c\n")
    expect("fields complement non-delimited passthrough",
           ["-f", "2", "-d", ":", "--complement"], (0, b"plain\n", b""), input_data=b"plain\n")
    expect("fields -s complement", ["-f", "2-3", "-d", ":", "-s", "--complement"],
           (0, b"a\n", b""), input_data=b"a:b:c\nplain\n")
    expect("fields missing final newline", ["-f", "2", "-d", ":"],
           (0, b"b\n", b""), input_data=b"a:b")
    expect("fields NUL delimiter", ["-f", "2", "--delimiter="],
           (0, b"b\n", b""), input_data=b"a\x00b\x00c\n")
    expect("fields NUL delimiter empty field", ["-f", "2", "-d", "", "--output-delimiter=|"],
           (0, b"\n", b""), input_data=b"a\x00\x00b\n")
    expect("fields newline delimiter at EOF", ["-d", "\n", "-f", "2"],
           (0, b"b\n", b""), input_data=b"a\nb\nc\n")
    expect("fields newline delimiter -s at EOF", ["-d", "\n", "-f", "2", "-s"],
           (0, b"", b""), input_data=b"a\n")
    expect("fields newline delimiter output delimiter", ["-d", "\n", "-f", "1,2", "--output-delimiter=|"],
           (0, b"a|b\n", b""), input_data=b"a\nb\nc\n")

    # ------------------------------------------------------------------
    # Fixed expectations: zero-terminated records
    # ------------------------------------------------------------------
    expect("zero-terminated bytes", ["-z", "-b", "2-3"], (0, b"bc\x00fg\x00", b""),
           input_data=b"abcd\x00efgh")
    expect("zero-terminated fields", ["-z", "-f", "2", "-d", ":"],
           (0, b"b\x00d\n\x00y\x00", b""), input_data=b"a:b\x00c:d\n\x00x:y")
    expect("zero-terminated fields default tab", ["-z", "-f", "2"],
           (0, b"b\x00", b""), input_data=b"a\tb\x00")
    expect("zero-terminated NUL delimiter special", ["-z", "-f", "1", "-d", ""],
           (0, b"a\x00", b""), input_data=b"a\x00b\x00c\x00")

    # ------------------------------------------------------------------
    # Fixed expectations: help, version, errors
    # ------------------------------------------------------------------
    help_result = run_ours(["--help"])
    if (
        help_result[0] == 0
        and help_result[2] == b""
        and help_result[1].startswith(b"Usage: cut OPTION... [FILE]...\n")
        and b"--output-delimiter=STRING" in help_result[1]
        and b"--zero-terminated" in help_result[1]
    ):
        passed += 1
    else:
        fail("help", "status 0 with GNU cut usage text", help_result)

    version_result = run_ours(["--version"])
    if (
        version_result[0] == 0
        and version_result[2] == b""
        and version_result[1].startswith(b"cut (Vaca) ")
    ):
        passed += 1
    else:
        fail("version", "status 0 and cut (Vaca) version text", version_result)

    expect("no list", [], try_help_error(b"you must specify a list of bytes, characters, or fields"))
    expect("two lists", ["-b1", "-f1"], try_help_error(b"only one list may be specified"))
    expect("delimiter must be one byte", ["-d", "::", "-f1"],
           try_help_error(b"the delimiter must be a single character"))
    expect("delimiter with byte mode", ["-b1", "-d:"],
           try_help_error(b"an input delimiter may be specified only when operating on fields"))
    expect("suppress with byte mode", ["-s", "-b1"],
           try_help_error(b"suppressing non-delimited lines makes sense\n\tonly when operating on fields"))
    expect("position zero", ["-b", "0"],
           try_help_error(b"byte/character positions are numbered from 1"))
    expect("field zero", ["-f", "0"], try_help_error(b"fields are numbered from 1"))
    expect("decreasing range", ["-b", "3-2"], try_help_error(b"invalid decreasing range"))
    expect("lone dash range", ["-f", "-"], try_help_error(b"invalid range with no endpoint: -"))
    expect("uint64 max rejected", ["-b", "18446744073709551615"],
           (1, b"", b"cut: byte/character offset '18446744073709551615' is too large\nTry 'cut --help' for more information.\n"))
    expect("invalid option", ["-x"],
           (1, b"", b"cut: invalid option -- 'x'\nTry 'cut --help' for more information.\n"))
    expect("missing short argument", ["-b"],
           (1, b"", b"cut: option requires an argument -- 'b'\nTry 'cut --help' for more information.\n"))
    expect("unrecognized long option", ["--unknown"],
           (1, b"", b"cut: unrecognized option '--unknown'\nTry 'cut --help' for more information.\n"))

    # Long abbreviations, assignments, and no-argument checks.
    expect("long option abbreviations", ["--out=X", "--b", "1-2", "--comp"],
           (0, b"c\n", b""), input_data=b"abc\n")
    expect("ambiguous long option", ["--c", "-b1"],
           (1, b"", b"cut: option '--c' is ambiguous; possibilities: '--characters' '--complement'\nTry 'cut --help' for more information.\n"))
    expect("long option rejects argument", ["--comp=x", "-b1"],
           (1, b"", b"cut: option '--complement' doesn't allow an argument\nTry 'cut --help' for more information.\n"))
    expect("double dash ends options", ["-b1", "--", "-"], (0, b"x\n", b""), input_data=b"xyz\n")

    # ------------------------------------------------------------------
    # Fixed expectations: files
    # ------------------------------------------------------------------
    with tempfile.TemporaryDirectory(prefix="vacacut-test-") as work:
        p1 = os.path.join(work, "one")
        p2 = os.path.join(work, "two")
        missing = os.path.join(work, "missing")
        with open(p1, "wb") as f:
            f.write(b"a:b:c\nnodelim\nx:y\n")
        with open(p2, "wb") as f:
            f.write(b"1:2:3\n")

        expect("single file", ["-f", "1,3", "-d", ":", p1], (0, b"a:c\nnodelim\nx\n", b""))
        expect("multiple files and stdin", ["-f", "2", "-d", ":", p1, "-", p2],
               (0, b"b\nnodelim\ny\nstdin\n2\n", b""), input_data=b"s:stdin\n")
        expect("missing then existing", ["-b", "1-2", missing, p1],
               (1, b"a:\nno\nx:\n", b"cut: " + missing.encode() + b": No such file or directory\n"))
        expect("empty file name", ["-b1", ""],
               (1, b"", b"cut: '': No such file or directory\n"))

        env_posix = os.environ.copy()
        env_posix["POSIXLY_CORRECT"] = "1"
        expect("POSIXLY_CORRECT stops option parsing", ["-b1", p1, "-f2"],
               (1, b"a\nn\nx\n", b"cut: -f2: No such file or directory\n"), env=env_posix)

        # Output write failure, when /dev/full exists.
        if os.path.exists("/dev/full"):
            with open("/dev/full", "wb") as full:
                proc = subprocess.run(
                    ["cut", "-b1"],
                    executable=OURS,
                    input=b"abc\n",
                    stdout=full,
                    stderr=subprocess.PIPE,
                )
            actual = (proc.returncode, b"", proc.stderr)
            expected = (1, b"", b"cut: write error: No space left on device\n")
            if actual == expected:
                passed += 1
            else:
                fail("write error", expected, actual)

    # ------------------------------------------------------------------
    # Differential corpus against GNU cut (when available)
    # ------------------------------------------------------------------
    gnu_version = None
    if GNU:
        code, out, _ = run_gnu(["--version"])
        if code == 0 and b"GNU coreutils" in out:
            gnu_version = out

    if gnu_version:
        # Help text should match exactly for the current GNU cut release.
        expect_diff("gnu help", ["--help"])

        # Range parser, option parser, and diagnostic corpus.
        diag_cases = [
            [], ["-b"], ["-d"], ["-f"], ["-x"], ["-bx"], ["-b0"], ["-b", "0"],
            ["-b", "1-0"], ["-b", "3-2"], ["-b", "-"], ["-b", ","], ["-b", "1,"],
            ["-b", "1,,2"], ["-b", "+1"], ["-b", " 1"], ["-b", "1 2 3"],
            ["-b", "1-2-3"], ["-b", "1--2"], ["-b", "x"], ["-f", "x"],
            ["-f", "1-2-3"], ["-f", "-"], ["-b", "18446744073709551615"],
            ["-f", "18446744073709551616"], ["-b", "999999999999999999999999"],
            ["-b", "1", "-f", "1"], ["-c1", "-b2"], ["-b1", "-b2"],
            ["-d", ":", "-b1"], ["-d", "::", "-f1"], ["-s", "-b1"],
            ["-s", "-d:", "-b1"], ["--unknown"], ["--o=X", "-f1"],
            ["--c", "-b1"], ["--comp=x", "-b1"], ["--help=x"], ["--out"],
            ["--unknown=x"], ["--=x"], ["---"], ["--", "-b"], ["-d", ""],
            ["--output-delimiter"], ["--delimiter"], ["--bytes"],
            ["-sn", "-b1"], ["-nsz", "-b1"], ["--co", "-b1"], ["--he"],
            ["-b", "x", "--help"], ["--unknown", "--help"],
        ]
        for index, args in enumerate(diag_cases):
            expect_diff("gnu diagnostic %d %r" % (index, args), args, input_data=b"abc\n")

        # Option permutations.
        option_sets = [
            ["-b1"], ["-b", "1"], ["--bytes=1"], ["--bytes", "1"], ["--b", "1"],
            ["-c1,3"], ["--characters=2-"], ["-f1,3"], ["-f", "1,3", "-d:"],
            ["--fields=1,3", "--delimiter=:"], ["--fields", "2", "--delimiter", ":"],
            ["-f2", "-d", ":", "-s"], ["-f2", "-d", ":", "--only-delimited"],
            ["-f1-", "-d:", "--complement"], ["-b1,3", "--complement"],
            ["-b1,2,4", "--complement", "--output-delimiter=XY"],
            ["-f1,3", "-d:", "--output-delimiter=>>"],
            ["-f1,3", "-d:", "--output-delimiter="],
            ["-b1,3", "--output-delimiter="], ["-z", "-b2-4"], ["-z", "-f2", "-d:"],
            ["-n", "-b1,3"], ["-sb1"], ["-s", "-b1"], ["--", "-b1"],
            ["-b1", "-n", "-s"], ["--b=1-"], ["--output=X", "--bytes=1,3"],
        ]
        sample = b"a:b:c\nplain\n:x::y:\n\nlast"
        for index, args in enumerate(option_sets):
            expect_diff("gnu option %d %r" % (index, args), args, input_data=sample)
            expect_diff("gnu option nofinal %d" % index, args, input_data=b"a:b:c")

        # Deterministic random input / option corpus.
        rng = random.Random(20261220)
        alphabet = [
            b"a", b"b", b"c", b" ", b"\t", b":", b"\n", b"\r", b"\x00",
            b"\x01", b"\x7f", b"xy", "é".encode(), "你".encode(),
            b"\xff", b"\xc3", b"\\", b";", b"12",
        ]
        inputs = [b"", b"\n", b"a", b"a\n", b":", b":\n", b"a:b:c\n",
                  b"nodelim\n", b"a\nb\nc\n", b"a\n\nb\n", b"a:b\nlast"]
        inputs.extend(
            b"".join(rng.choice(alphabet) for _ in range(rng.randrange(0, 48)))
            for _ in range(36)
        )
        specs = [
            "1", "2", "3", "5", "1,3", "2-3", "1-", "-2", "-1", "2,4-5",
            "1-2,4-5", "1-2,3-4", "4,2,1-3", "1-2,2-4", "1 3", "8-",
            "10-20", "1,1,1", "2-9,3-4", "3-6,1-2,8-9,4-7",
        ]
        byte_flags = [
            [], ["--complement"], ["--output-delimiter=XX"],
            ["--complement", "--output-delimiter="], ["-z"],
            ["-z", "--complement", "--output-delimiter=,"],
        ]
        for index in range(240):
            spec = rng.choice(specs)
            mode = rng.choice(["-b", "-c"])
            flags = rng.choice(byte_flags)
            data = rng.choice(inputs)
            expect_diff("gnu random bytes %d %s %r %r" % (index, mode, spec, flags),
                        [mode, spec] + flags, input_data=data)

        field_flags = [
            [], ["-s"], ["--complement"], ["-s", "--complement"],
            ["--output-delimiter=XX"], ["--output-delimiter="],
            ["-s", "--output-delimiter=,"], ["--output-delimiter=<->"],
        ]
        field_delims = [":", "\t", "a", "\n", ""]
        for index in range(280):
            spec = rng.choice(specs)
            delim = rng.choice(field_delims)
            flags = rng.choice(field_flags)
            data = rng.choice(inputs)
            prefix = ["-z"] if rng.randrange(4) == 0 else []
            expect_diff("gnu random fields %d %s %r %r %r" % (index, spec, delim, flags, prefix),
                        prefix + ["-f", spec, "-d", delim] + flags, input_data=data)

        # Delimiter equal to the record delimiter (special EOF handling).
        newline_inputs = [
            b"a\nb\nc\n", b"a\nb\nc", b"a\n\nb\n", b"\n", b"\n\n", b"",
            b"a", b"a\n", b"a\nb", b"\n\n\na\n", b"a\n\n", b"a\n\n\n",
            b"abc", b"abc\n",
        ]
        for index, spec in enumerate(specs[:12]):
            flags = rng.choice(field_flags)
            data = rng.choice(newline_inputs)
            expect_diff("gnu newline delimiter %d" % index,
                        ["-d", "\n", "-f", spec] + flags, input_data=data)

        # Diagnostics with awkward bytes and locale quote marks.
        for locale in ["C", "C.UTF-8", "en_US.UTF-8"]:
            env = os.environ.copy()
            env["LC_ALL"] = locale
            if run_gnu(["--version"], env=env)[0] != 0:
                continue
            for index, data in enumerate([b"a:b:c\n", b"a\tb\tc\n"]):
                spec = b"1\xff" if index == 0 else b"1\x07x"
                expect_diff_raw("gnu locale quote %s %d" % (locale, index),
                                [b"-b", spec], input_data=data, env=env)
                expect_diff_raw("gnu locale field quote %s %d" % (locale, index),
                                [b"-f", spec], input_data=data, env=env)
            expect_diff("gnu locale invalid range %s" % locale,
                        ["-b", "x"], input_data=b"abc\n", env=env)

        # File operands, multiple streams, odd names, and POSIXLY_CORRECT.
        with tempfile.TemporaryDirectory(prefix="vacacut-diff-") as work:
            files = {}
            for name, data in [
                ("a", b"a:b:c\nnodelim\nx:y\n"),
                ("b", b""),
                ("c", b"\n\n"),
                ("d", b"one\ntwo"),
                ("e", b"1\x002\x00\x00x:y\x00"),
                ("f", b"\xff\xfe:val\nsecond\n"),
                ("h", b"a:b:c"),
            ]:
                path = os.path.join(work, name)
                with open(path, "wb") as stream:
                    stream.write(data)
                files[name] = path
            missing = os.path.join(work, "missing")
            os.mkdir(os.path.join(work, "dir"))

            file_cases = [
                ["-b", "1-2", files["a"], files["b"], files["c"], files["d"]],
                ["-f", "2", "-d", ":", files["a"], files["a"], files["c"]],
                ["-f", "2", "-d", ":", "-s", files["a"], files["h"], files["d"]],
                ["-z", "-f", "2", files["e"]],
                ["-b", "1,3", files["f"]],
                ["-f", "1", "-d", ":", files["a"], missing, files["b"]],
                ["-f", "1", "-d", ":", files["a"], os.path.join(work, "dir"), files["b"]],
                [files["a"], "-f", "2", "-d", ":"],
                ["-f", "2", "-d", ":", files["a"], "-", files["c"]],
                ["-b", "2-3", "-", files["a"], "-"],
                ["-b", "1", "-", "-"],
            ]
            for index, args in enumerate(file_cases):
                expect_diff("gnu files %d" % index, args, input_data=b"stdin:data\nmore\n")

            weird = [
                b"a b", b"a'b", b"a\"b", b"a\\b", b"a\nb", b"a\tb", b"a\x01b",
                "café".encode(), b"\xffname", b"a=b", b"a:b", b"a!b",
                b"a$b", b"a{b}", b"a]b",
            ]
            raw_work = os.fsencode(work)
            for index, part in enumerate(weird):
                path = os.path.join(raw_work, b"w" + str(index).encode() + b"_" + part)
                with open(path, "wb") as stream:
                    stream.write(b"x:y:z\n")
                expect_diff_raw("gnu weird name %d" % index,
                                [b"-b", b"1", path], input_data=b"stdin\n")
                expect_diff_raw("gnu weird name missing %d" % index,
                                [b"-b", b"1", path + b"-missing"], input_data=b"")

            env_posix = os.environ.copy()
            env_posix["POSIXLY_CORRECT"] = "1"
            for index, args in enumerate([
                [files["a"], "-b", "1"],
                ["-b", "1", files["a"], "-f", "2"],
                ["-b", "1", "--", files["a"], "-x"],
                ["-b", "1", files["a"], "--help"],
            ]):
                expect_diff("gnu POSIXLY_CORRECT %d" % index, args,
                            input_data=b"stdin\n", env=env_posix)

    print("passed:", passed, "failed:", failed)
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
