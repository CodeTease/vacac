#!/usr/bin/env python3
"""Run the deterministic adversarial Vaca corpus against a release compiler."""

from concurrent.futures import ThreadPoolExecutor
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


CORPUS = Path(__file__).resolve().parent
ROOT = CORPUS.parents[1]
DEFAULT_COMPILER = ROOT / "target" / "release" / "vacac"
TIMEOUT_SECONDS = 60
OPT_LEVELS = ("-O0", "-O1", "-O2", "-O3")
OPTION_VALUES = (
    "-o",
    "--emit-obj",
    "--link-object",
    "--link-search",
    "--link-lib",
    "--emit-llvm",
)
COMPILER_PATH = None
OPT_LEVEL = None
TEST_GC = os.environ.get("VACAC_TEST_GC", "precise")
if TEST_GC not in ("precise", "off"):
    raise SystemExit("VACAC_TEST_GC must be 'precise' or 'off'")
GC_FLAG = {"precise": "--gc=precise", "off": "--gc=off"}[TEST_GC]


def add_gc_flag(command):
    """Append the selected GC mode unless the case selects one itself."""
    # Program arguments after a real `--` separator must not receive compiler
    # flags, and a `--` consumed as an option value is not a separator.
    insert_at = len(command)
    index = 1  # Skip the compiler path.
    while index < len(command):
        argument = command[index]
        if argument == "--":
            insert_at = index
            break
        if argument == "--gc" or argument.startswith("--gc="):
            return command
        if argument in OPTION_VALUES:
            index += 1
        index += 1
    command.insert(insert_at, GC_FLAG)
    return command


def run(command, *, timeout=TIMEOUT_SECONDS, **kwargs):
    command = [str(part) for part in command]
    if command[0] == COMPILER_PATH:
        if OPT_LEVEL and "--check" not in command:
            command.append(OPT_LEVEL)
        add_gc_flag(command)
    # Runtime children inherit this process's environment, including
    # VACA_GC_STRESS=1 when the precise-GC matrix sets it.
    return subprocess.run(
        command,
        capture_output=True,
        text=True,
        timeout=timeout,
        **kwargs,
    )


def format_failure(label, summary, result):
    lines = [f"[FAIL] {label}: {summary}"]
    if result.stdout:
        lines.append(f"  stdout: {result.stdout!r}")
    if result.stderr:
        lines.append(f"  stderr: {result.stderr}")
    return False, "\n".join(lines)


def check_result(label, result, *, code=0, stderr_contains=None, stdout=None):
    errors = []
    if result.returncode != code:
        errors.append(f"exit {result.returncode}, expected {code}")
    if stderr_contains and stderr_contains not in result.stderr:
        errors.append(f"stderr does not contain {stderr_contains!r}")
    if stdout is not None and result.stdout != stdout:
        errors.append(f"stdout {result.stdout!r}, expected {stdout!r}")
    if "panicked at" in result.stderr or "internal compiler error" in result.stderr.lower():
        errors.append("compiler reported an internal panic/error")
    if errors:
        return format_failure(label, "; ".join(errors), result)
    return True, f"[PASS] {label}"


def diagnostic_case(compiler, label, filename, expected_message):
    return check_result(
        label,
        run([compiler, CORPUS / filename, "--check", "--json"]),
        code=1,
        stderr_contains=expected_message,
    )


def parser_json_case(compiler):
    label = "parser recovery emits multiple valid JSON diagnostics"
    result = run([compiler, CORPUS / "parser_recovery.vca", "--check", "--json"])
    valid = result.returncode == 1 and not result.stdout
    try:
        diagnostics = [json.loads(line) for line in result.stderr.splitlines()]
    except json.JSONDecodeError as error:
        diagnostics = []
        valid = False
        parse_error = str(error)
    else:
        parse_error = ""
    required = {"severity", "file", "line", "column", "end_column", "message"}
    valid = valid and len(diagnostics) == 2
    valid = valid and all(required <= diagnostic.keys() for diagnostic in diagnostics)
    valid = valid and all(diagnostic["severity"] == "error" for diagnostic in diagnostics)
    valid = valid and {diagnostic["line"] for diagnostic in diagnostics} == {3, 7}
    valid = valid and all(diagnostic["file"] for diagnostic in diagnostics)
    if "panicked at" in result.stderr:
        valid = False
    if valid:
        return True, f"[PASS] {label}"
    return format_failure(
        label,
        f"got {result.returncode}, {len(diagnostics)} parsed diagnostics {parse_error}",
        result,
    )


def malformed_match_json_case(compiler):
    label = "malformed match arm reports valid JSON and recovery terminates"
    result = run([compiler, CORPUS / "parser_match_recovery.vca", "--check", "--json"])
    try:
        diagnostics = [json.loads(line) for line in result.stderr.splitlines()]
    except json.JSONDecodeError as error:
        diagnostics = []
        parse_error = str(error)
    else:
        parse_error = ""
    valid = result.returncode == 1 and not result.stdout and len(diagnostics) == 1
    valid = valid and all(
        {"severity", "file", "line", "column", "end_column", "message"} <= diagnostic.keys()
        for diagnostic in diagnostics
    )
    valid = valid and "expected `;` or `}`" in diagnostics[0]["message"] if diagnostics else False
    valid = valid and "panicked at" not in result.stderr
    if valid:
        return True, f"[PASS] {label}"
    return format_failure(
        label,
        f"got {result.returncode}, {len(diagnostics)} parsed diagnostics {parse_error}",
        result,
    )


def apply_edit(source, edit):
    lines = source.splitlines(keepends=True)
    characters = list(lines[edit["line"] - 1])
    start = edit["column"] - 1
    end = edit["end_column"] - 1
    assert "".join(characters[start:end]) == edit["expected"], edit
    characters[start:end] = list(edit["replacement"])
    lines[edit["line"] - 1] = "".join(characters)
    return "".join(lines)


def fixit_case(compiler, label, source, expected_applicability):
    with tempfile.TemporaryDirectory(prefix="vacac-fuzz-fixit-") as temporary:
        path = Path(temporary) / "main.vca"
        path.write_text(source, encoding="utf-8")
        result = run([compiler, path, "--check", "--json"])
        try:
            diagnostics = [json.loads(line) for line in result.stderr.splitlines()]
        except json.JSONDecodeError:
            diagnostics = []
        edits = [
            (suggestion["applicability"], suggestion["edit"])
            for diagnostic in diagnostics
            for suggestion in diagnostic.get("suggestions", [])
            if "edit" in suggestion
        ]
        ok = (
            result.returncode == 1
            and len(diagnostics) == 1
            and len(edits) == 1
            and edits[0][0] == expected_applicability
            and path.read_text(encoding="utf-8") == source
        )
        if ok:
            fixed = apply_edit(source, edits[0][1])
            assert fixed != source
            fixed_path = Path(temporary) / "fixed.vca"
            fixed_path.write_text(fixed, encoding="utf-8")
            repaired = run([compiler, fixed_path, "--check", "--quiet"])
            ok = repaired.returncode == 0
        if ok:
            return True, f"[PASS] {label}"
        return format_failure(
            label,
            f"exit {result.returncode}, {len(diagnostics)} diagnostic(s)",
            result,
        )


def make_deep_modules(temporary_directory):
    depth = 48
    project = Path(temporary_directory) / "deep_modules"
    shutil.rmtree(project, ignore_errors=True)
    project.mkdir(parents=True)
    chain = [f"level_{index}" for index in range(depth)]
    qualified = "::".join(chain)
    (project / "main.vca").write_text(
        f"mod {chain[0]};\n"
        f"fn deepest() -> i64 {{ {qualified}::value() }}\n"
        f"fn main() -> i64 {{ {chain[0]}::value() + deepest() - 84 }}\n",
        encoding="utf-8",
    )
    for index, module in enumerate(chain):
        directory = project.joinpath(*chain[:index])
        directory.mkdir(parents=True, exist_ok=True)
        path = directory / f"{module}.vca"
        if index + 1 == depth:
            source = "pub fn value() -> i64 { 42 }\n"
        else:
            child = chain[index + 1]
            source = (
                f"mod {child};\nuse {child}::value as next_value;\n"
                f"pub fn value() -> i64 {{ next_value() }}\n"
            )
        path.write_text(source, encoding="utf-8")
    return project / "main.vca"


def deep_modules_case(compiler):
    with tempfile.TemporaryDirectory(prefix="vacac-fuzz-modules-") as temporary:
        module_source = make_deep_modules(Path(temporary))
        return check_result(
            "48-level nested module load, resolution, and execution",
            run([compiler, module_source, "--run"]),
        )


def scalar_ffi_case(compiler):
    with tempfile.TemporaryDirectory(prefix="vacac-fuzz-ffi-") as temporary:
        object_file = Path(temporary) / "support.o"
        native = run(["cc", "-c", CORPUS / "scalar_ffi_support.c", "-o", object_file])
        ok, message = check_result("compile scalar C FFI support object", native)
        if not ok:
            return False, message
        return check_result(
            "scalar C FFI calls i64/f32/f64/unit functions",
            run([
                compiler, CORPUS / "scalar_ffi.vca", "--run",
                "--link-object", object_file,
            ]),
        )


def pointer_ffi_case(compiler):
    with tempfile.TemporaryDirectory(prefix="vacac-fuzz-pointer-ffi-") as temporary:
        object_file = Path(temporary) / "support.o"
        native = run(["cc", "-c", CORPUS / "pointer_string_ffi_support.c", "-o", object_file])
        ok, message = check_result("compile pointer/string C FFI support object", native)
        if not ok:
            return False, message
        return check_result(
            "pointer and string C FFI round-trip, null, and pointer mutation",
            run([
                compiler, CORPUS / "pointer_string_ffi.vca", "--run",
                "--link-object", object_file,
            ]),
        )


def emit_llvm_case(compiler):
    with tempfile.TemporaryDirectory(prefix="vacac-fuzz-ir-") as temporary:
        ir_file = Path(temporary) / "closure.ll"
        result = run([
            compiler, CORPUS / "returned_closure_capture.vca",
            "--emit-llvm", ir_file, "--quiet",
        ])
        ok = result.returncode == 0 and ir_file.is_file() and ir_file.stat().st_size > 0
        if ok:
            ok = "define" in ir_file.read_text(encoding="utf-8")
        if ok:
            return check_result("emit verified LLVM for closure capture", result)
        return format_failure(
            "emit verified LLVM for closure capture",
            f"exit {result.returncode}, missing or invalid IR",
            result,
        )


def parse_arguments():
    global COMPILER_PATH, OPT_LEVEL
    compiler = DEFAULT_COMPILER
    compiler_was_set = False
    for argument in sys.argv[1:]:
        if argument in OPT_LEVELS:
            if OPT_LEVEL is not None:
                raise SystemExit("error: optimization level may be specified only once")
            OPT_LEVEL = argument
        elif argument.startswith("-"):
            raise SystemExit(f"error: unsupported argument: {argument}")
        elif compiler_was_set:
            raise SystemExit(f"error: unexpected argument: {argument}")
        else:
            compiler = Path(argument).resolve()
            compiler_was_set = True
    if not compiler.is_file():
        raise SystemExit(f"compiler binary not found: {compiler}")
    COMPILER_PATH = str(compiler)
    return compiler


def main():
    compiler = parse_arguments()

    tasks = [
        lambda: check_result(
            "shared-reference reborrow and generic lifetime return check",
            run([compiler, CORPUS / "shared_reborrow.vca", "--check", "--quiet"]),
        ),
        lambda: check_result(
            "mutable-reference reborrow and named return",
            run([compiler, CORPUS / "mutable_reborrow.vca", "--run"]),
        ),
        lambda: diagnostic_case(
            compiler, "a live child reborrow blocks its parent", "mutable_reborrow_conflict.vca",
            "cannot access `value` while it is mutably borrowed",
        ),
        lambda: diagnostic_case(
            compiler, "mutable loan blocks overlapping write", "mutable_loan_conflict.vca",
            "cannot access `value` while it is mutably borrowed",
        ),
        lambda: check_result(
            "unused reference bindings hold no loan",
            run([compiler, CORPUS / "nll_dead_loan.vca", "--run"]),
        ),
        lambda: diagnostic_case(
            compiler, "a loan used later in a loop stays live across the back edge",
            "nll_loop_back_edge.vca",
            "cannot access `value` while it is mutably borrowed",
        ),
        lambda: diagnostic_case(
            compiler, "overlapping mutable call arguments are rejected", "mutable_alias_call.vca",
            "overlapping mutable references cannot be passed to the same call",
        ),
        lambda: diagnostic_case(
            compiler, "wrong named lifetime origin is rejected", "lifetime_wrong_origin.vca",
            "returned reference has lifetime `'b`, expected `'a`",
        ),
        lambda: diagnostic_case(
            compiler, "local reference cannot escape its function", "lifetime_local_escape.vca",
            "cannot return a reference that does not originate from a parameter",
        ),
        lambda: diagnostic_case(
            compiler, "undeclared lifetime name is rejected", "lifetime_undeclared.vca",
            "undeclared lifetime `'b`",
        ),
        lambda: check_result(
            "reference returns through function values and lambdas",
            run([compiler, CORPUS / "function_value_reference_return.vca", "--run"]),
        ),
        lambda: diagnostic_case(
            compiler, "function value return keeps its argument loaned",
            "function_value_reference_conflict.vca",
            "cannot modify `answer` while it is borrowed",
        ),
        lambda: check_result(
            "returned closures keep captured parameter references loaned",
            run([compiler, CORPUS / "function_value_capture_return.vca", "--run"]),
        ),
        lambda: diagnostic_case(
            compiler, "closure capture cannot escape through vector storage",
            "function_value_capture_escape.vca",
            "cannot assign a reference to a binding that does not outlive the destination",
        ),
        lambda: diagnostic_case(
            compiler, "closure capture cannot escape through a loop break value",
            "loop_break_capture_escape.vca",
            "a reference to a block-local binding cannot escape its scope",
        ),
        lambda: diagnostic_case(
            compiler, "closure returned through a loop break keeps its parameter loaned",
            "loop_break_capture_loan.vca",
            "cannot modify `value` while it is borrowed",
        ),
        lambda: diagnostic_case(
            compiler, "match over a loop break value drops dead loop-body loans",
            "loop_break_scrutinee_loan.vca",
            "cannot modify `x` while it is borrowed",
        ),
        lambda: check_result(
            "distinct constant array places permit a mutable loan",
            run([compiler, CORPUS / "mutable_array_disjoint.vca", "--run"]),
        ),
        lambda: diagnostic_case(
            compiler, "unknown array index conservatively overlaps a mutable loan",
            "mutable_array_dynamic_conflict.vca",
            "cannot modify `values` while it is borrowed",
        ),
        lambda: diagnostic_case(
            compiler, "generic expansion hits the 512-instance diagnostic", "generic_specialization_limit.vca",
            "generic specialization exceeded the limit of 512",
        ),
        lambda: diagnostic_case(
            compiler, "generic impl overlap is rejected", "trait_impl_overlap.vca",
            "conflicting implementations of trait `Show`",
        ),
        lambda: diagnostic_case(
            compiler, "trait specialization hits the shared instance limit", "trait_specialization_limit.vca",
            "generic specialization exceeded the limit of 512",
        ),
        lambda: diagnostic_case(
            compiler, "missing trait implementation reports the instantiation", "trait_missing_impl.vca",
            "type `bool` does not implement trait `Show`",
        ),
        lambda: diagnostic_case(
            compiler, "malformed trait declarations report syntax errors", "trait_parser_recovery.vca",
            "expected `;` or a `{` default body after trait function signature",
        ),
        lambda: check_result(
            "generic traits dispatch through inferred and explicit arguments",
            run([compiler, CORPUS / "generic_trait_ok.vca", "--run"]),
            stdout="42\n41\n",
        ),
        lambda: diagnostic_case(
            compiler, "generic trait arguments cannot be inferred from nothing",
            "generic_trait_inference.vca",
            "cannot infer trait type argument `T` for `Tag::tag`",
        ),
        lambda: diagnostic_case(
            compiler, "generic trait argument arity is checked in impl heads",
            "generic_trait_arity.vca",
            "trait `Tag` expects 1 type argument(s), got 0",
        ),
        lambda: diagnostic_case(
            compiler, "trait argument shorthand is rejected with guidance",
            "generic_trait_shorthand.vca",
            "is not supported; write `<Self as Tag<...>>::tag(...)`",
        ),
        lambda: diagnostic_case(
            compiler, "expanding trait proofs stop at the depth limit",
            "generic_trait_proof_limit.vca",
            "trait bound proof exceeded the limit of 128",
        ),
        lambda: diagnostic_case(
            compiler, "raw NUL byte in a string literal is rejected", "raw_nul_literal.vca",
            "NUL characters are not supported in string literals",
        ),
        lambda: diagnostic_case(
            compiler, "unexpected non-ASCII character reports the whole scalar", "unexpected_unicode_character.vca",
            "unexpected character `λ`",
        ),
        lambda: check_result(
            "imports alias modules, types, traits, and variants",
            run([compiler, CORPUS / "import_variants.vca", "--run"]),
            stdout="8\n",
        ),
        lambda: diagnostic_case(
            compiler, "a duplicate import alias is rejected", "import_duplicate_alias.vca",
            "import name `Item` is imported more than once",
        ),
        lambda: diagnostic_case(
            compiler, "an import that collides with a declaration is rejected", "import_name_collision.vca",
            "import name `value` conflicts with function `value` declared in this module",
        ),
        lambda: diagnostic_case(
            compiler, "an unknown import path is rejected", "import_unknown_path.vca",
            "cannot import `absent::value`: no module or declaration has that path",
        ),
        lambda: diagnostic_case(
            compiler, "malformed imports report syntax errors and recover", "import_parser_recovery.vca",
            "expected name after `::` in import",
        ),
        lambda: parser_json_case(compiler),
        lambda: malformed_match_json_case(compiler),
        lambda: fixit_case(
            compiler,
            "machine-applicable semicolon insertion round-trips",
            "fn main() -> i64 {\n    let value = 1\n    return value;\n}\n",
            "machine_applicable",
        ),
        lambda: fixit_case(
            compiler,
            "maybe-incorrect reference binding replacement round-trips",
            "fn main() -> i64 {\n    let value = 1;\n    let reference = &value;\n    0\n}\n",
            "maybe_incorrect",
        ),
        lambda: check_result(
            "deeply nested enum payload patterns dispatch and terminate",
            run([compiler, CORPUS / "nested_match_deep.vca", "--run"]),
        ),
        lambda: diagnostic_case(
            compiler, "nested field coverage stays non-exhaustive", "nested_match_matrix.vca",
            "non-exhaustive match on `Pair`",
        ),
        lambda: check_result(
            "the remaining nested product combination satisfies coverage",
            run([compiler, CORPUS / "nested_match_matrix_ok.vca", "--check", "--quiet"]),
        ),
        lambda: check_result(
            "trait default bodies inherit and override through generic impls",
            run([compiler, CORPUS / "trait_default_body.vca", "--run"]),
            stdout="<int>\noverride\n",
        ),
        lambda: check_result(
            "i64::MIN literal is valid",
            run([compiler, CORPUS / "i64_min_valid.vca", "--run"]),
            stdout="-9223372036854775808\n",
        ),
        lambda: check_result(
            "negating i64::MIN traps with status 1",
            run([compiler, CORPUS / "i64_min_overflow.vca", "--run"]),
            code=1,
        ),
        lambda: check_result(
            "IEEE infinities, NaN, f32, and signed zero",
            run([compiler, CORPUS / "float_ieee_edges.vca", "--run"]),
            stdout="inf\n-inf\nnan\n-inf\n-0\n",
        ),
        lambda: check_result(
            "returned closure retains its aggregate capture",
            run([compiler, CORPUS / "returned_closure_capture.vca", "--run"]),
        ),
        lambda: check_result(
            "closure aliases share persistent mutable capture state",
            run([compiler, CORPUS / "stateful_closure_capture.vca", "--run"]),
            stdout="1\n2\n1\n3\n",
        ),
        lambda: deep_modules_case(compiler),
        lambda: scalar_ffi_case(compiler),
        lambda: pointer_ffi_case(compiler),
        lambda: emit_llvm_case(compiler),
    ]

    workers = max(1, os.cpu_count() or 2)
    failures = 0
    executor = ThreadPoolExecutor(max_workers=workers)
    futures = []
    try:
        for task in tasks:
            futures.append(executor.submit(task))
        for future in futures:
            ok, message = future.result()
            print(message)
            if not ok:
                failures += 1
    except BaseException:
        for future in futures:
            future.cancel()
        executor.shutdown(wait=False, cancel_futures=True)
        raise
    executor.shutdown(wait=True)

    mode = OPT_LEVEL or "default optimization"
    print(f"\nCorpus result ({mode}): {failures} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except subprocess.TimeoutExpired as error:
        print(f"[FAIL] timeout after {error.timeout}s: {error.cmd}", file=sys.stderr)
        raise SystemExit(1)
