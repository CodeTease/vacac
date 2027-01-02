use super::common::{assert_compile_error, compile_and_run, run_compiler_with_args};
use std::fs;

fn assert_success(source: &str, name: &str, stdout: &str) {
    let output = compile_and_run(source, name);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout);
}

#[test]
fn async_functions_are_cold_suspend_and_memoize_results() {
    assert_success(
        r#"
        use std::task;

        async fn answer(value: i64) -> i64 {
            println("answer");
            const values: Vec<i64> = vec_new();
            vec_push(values, value);
            const text = "suspended:" + "managed";
            await task::yield_now();
            await task::yield_now();
            if len(values) != 1 || text == "" { return -1; }
            values[0] + 1
        }

        async fn sum_two() -> i64 {
            const first = task::spawn(answer(20));
            const second = task::spawn(answer(21));
            const a = await first;
            const b = await first;
            const c = await second;
            a + b + c
        }

        fn main() -> i64 {
            const result = task::block_on(sum_two());
            print_i64(result);
            result - 64
        }
    "#,
        "async_cold_memoized",
        "answer\nanswer\n64\n",
    );
}

#[test]
fn async_survives_gc_stress_at_o0_and_o3() {
    let source = r#"
        use std::task;
        use std::gc;

        async fn make_text(seed: i64) -> str {
            const values: Vec<str> = vec_new();
            vec_push(values, "left:" + "right");
            vec_push(values, "tail");
            await task::yield_now();
            gc::collect();
            await task::sleep_millis(1);
            if seed != 42 || len(values) != 2 || values[0] != "left:right" { return "bad"; }
            values[1]
        }

        fn main() -> i64 {
            println(task::block_on(make_text(42)));
            0
        }
    "#;
    for optimization in ["-O0", "-O3"] {
        let (dir, output) =
            run_compiler_with_args(source, "async_gc_matrix", &["--run", optimization]);
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "tail\n");
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn async_control_flow_generics_and_unit_results_work() {
    assert_success(
        r#"
        use std::task;

        async fn identity<T>(value: T) -> T {
            await task::yield_now();
            value
        }

        async fn sum(limit: i64) -> i64 {
            let total = 0;
            for index in 0..limit {
                if index == 3 { continue; }
                total = total + await identity::<i64>(index);
            }
            match total {
                0 => { -1 },
                value => { value },
            }
        }

        async fn run() -> unit {
            await task::yield_now();
            print_i64(await identity::<i64>(42));
            print_i64(await sum(5));
            return;
        }

        fn main() -> i64 { task::block_on(run()); 0 }
    "#,
        "async_generics_control",
        "42\n7\n",
    );
}

#[test]
fn spawn_is_cold_and_yield_is_fifo() {
    assert_success(
        r#"
        use std::task;

        async fn worker(id: i64) -> i64 {
            print_i64(id);
            await task::yield_now();
            print_i64(id + 10);
            id
        }

        async fn parent() -> i64 {
            print_i64(0);
            task::spawn(worker(1));
            task::spawn(worker(2));
            print_i64(3);
            await task::yield_now();
            print_i64(4);
            0
        }

        fn main() -> i64 { task::block_on(parent()) }
    "#,
        "async_fifo",
        "0\n3\n1\n2\n4\n11\n12\n",
    );
}

#[test]
fn block_on_drains_spawned_work_even_when_handles_are_dropped() {
    assert_success(
        r#"
        use std::task;

        async fn child() -> i64 {
            await task::yield_now();
            print_i64(7);
            7
        }

        async fn parent() -> i64 {
            task::spawn(child());
            await task::yield_now();
            print_i64(3);
            3
        }

        fn main() -> i64 { task::block_on(parent()) - 3 }
    "#,
        "async_structured_drain",
        "3\n7\n",
    );
}

#[test]
fn async_rejects_borrowed_futures_through_spawn_aggregates_and_returns() {
    assert_compile_error(
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        async fn run() -> i64 {
            const x = 5;
            const r = &x;
            const f = fn() -> i64 { *r };
            task::spawn(hold(f));
            0
        }
        fn main() -> i64 { 0 }
    "#,
        "async_spawn_borrowed_future",
        "cannot schedule a future that borrows a local binding",
    );
    assert_compile_error(
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn bad() -> i64 {
            let x = 5;
            const r = &x;
            const f = fn() -> i64 { *r };
            const fut = hold(f);
            const stored = (fut,);
            x = 6;
            const again = stored;
            0
        }
        fn main() -> i64 { 0 }
    "#,
        "async_borrowed_future_tuple_mutation",
        "cannot modify `x` while it is borrowed",
    );
    assert_compile_error(
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn bad() -> Future<fn() -> i64> {
            const x = 5;
            const r = &x;
            const f = fn() -> i64 { *r };
            hold(f)
        }
        fn main() -> i64 { 0 }
    "#,
        "async_return_borrowed_future",
        "cannot return a value containing a reference to a local binding",
    );
}

#[test]
fn async_scheduling_summaries_keep_edges_after_ignored_future() {
    for source in [
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn forward(f: Future<fn() -> i64>) -> i64 {
            const x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            const bad = hold(cb);
            const cleaned = ignore(bad);
            task::spawn(cleaned);
            task::spawn(f);
            0
        }
        fn ignore(f: Future<fn() -> i64>) -> Future<i64> { clean() }
        async fn clean() -> i64 { 1 }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(bad);
            0
        }
        "#,
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn ignore(f: Future<fn() -> i64>) -> Future<i64> { clean() }
        async fn clean() -> i64 { 1 }
        fn forward(f: Future<fn() -> i64>) -> i64 {
            const x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            const bad = hold(cb);
            const cleaned = ignore(bad);
            task::spawn(cleaned);
            task::spawn(f);
            0
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(bad);
            0
        }
        "#,
    ] {
        assert_compile_error(
            source,
            "async_scheduling_after_ignored_future",
            "cannot schedule a future that borrows a local binding",
        );
    }
}

#[test]
fn async_scheduling_summaries_survive_body_errors_before_edges() {
    for source in [
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(bad);
            0
        }
        fn forward(f: Future<fn() -> i64>) -> i64 {
            const broken = 1 + true;
            task::spawn(f);
            0
        }
        "#,
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn spawner(f: Future<fn() -> i64>) -> i64 {
            task::spawn(f);
            0
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(spawner, bad);
            0
        }
        fn forward(run: fn(Future<fn() -> i64>) -> i64, f: Future<fn() -> i64>) -> i64 {
            const broken = 1 + true;
            run(f);
            0
        }
        "#,
    ] {
        assert_compile_error(
            source,
            "async_scheduling_after_body_error",
            "cannot schedule a future that borrows a local binding",
        );
    }
}

#[test]
fn async_rejects_borrowed_futures_in_future_aggregates() {
    assert_compile_error(
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> i64 { f() }
        fn make(f: fn() -> i64) -> (Future<i64>,) { (hold(f),) }
        fn bad() -> (Future<i64>,) {
            const x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            make(cb)
        }
        fn main() -> i64 { 0 }
    "#,
        "async_return_borrowed_future_aggregate",
        "cannot return a value containing a reference to a local binding",
    );
    for source in [
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> i64 { f() }
        fn bad() -> i64 {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            const fut = hold(cb);
            const stored = (fut,);
            x = 6;
            const again = stored;
            0
        }
        fn main() -> i64 { 0 }
        "#,
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> i64 { f() }
        fn make(f: fn() -> i64) -> (Future<i64>,) { (hold(f),) }
        fn bad() -> i64 {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            const stored = make(cb);
            x = 6;
            const again = stored;
            0
        }
        fn main() -> i64 { 0 }
        "#,
    ] {
        assert_compile_error(
            source,
            "async_local_borrowed_future_aggregate_mutation",
            "cannot modify `x` while it is borrowed",
        );
    }
    assert_success(
        r#"
        use std::task;
        async fn clean() -> i64 { 1 }
        fn ignore(f: fn() -> i64) -> (Future<i64>,) { (clean(),) }
        fn main() -> i64 {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            const stored = ignore(cb);
            x = 6;
            const again = stored;
            0
        }
    "#,
        "async_future_aggregate_factory_ignores_callback",
        "",
    );
}

#[test]
fn async_scheduling_propagates_through_forwarding_paths() {
    for source in [
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn launch(f: Future<fn() -> i64>) -> i64 { task::spawn(f); 0 }
        fn forward(f: Future<fn() -> i64>) -> i64 {
            match (f,) { (g,) => { launch(g) }, }
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(bad);
            0
        }
        "#,
        r#"
        use std::task;
        struct Holder { fut: Future<fn() -> i64> }
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn launch(f: Future<fn() -> i64>) -> i64 { task::spawn(f); 0 }
        fn forward(f: Future<fn() -> i64>) -> i64 {
            let holder = Holder { fut: f };
            holder.fut = f;
            launch(holder.fut);
            0
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(bad);
            0
        }
        "#,
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn launch(f: Future<fn() -> i64>) -> i64 { task::spawn(f); 0 }
        fn forward(f: Future<fn() -> i64>) -> i64 {
            let v: Vec<Future<fn() -> i64>> = vec_new();
            const alias = v;
            vec_push(v, f);
            launch(alias[0]);
            0
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(bad);
            0
        }
        "#,
        r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn launch(start: fn() -> Future<fn() -> i64>) -> i64 { task::spawn(start()); 0 }
        fn forward(f: Future<fn() -> i64>) -> i64 {
            const start = fn() -> Future<fn() -> i64> { f };
            launch(start);
            0
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            forward(bad);
            0
        }
        "#,
    ] {
        assert_compile_error(
            source,
            "async_scheduling_forwarding_path",
            "cannot schedule a future that borrows a local binding",
        );
    }
}

#[test]
fn async_rejects_invalid_await_and_reference_boundaries() {
    assert_compile_error(
        "fn main() -> i64 { await 1; 0 }",
        "await_outside_async",
        "`await` is only allowed",
    );
    assert_compile_error(
        "async fn bad() -> i64 { await 1 } fn main() -> i64 { 0 }",
        "await_non_future",
        "requires a Future",
    );
    assert_compile_error(
        "async fn bad<'a>(value: &'a i64) -> i64 { *value } fn main() -> i64 { 0 }",
        "async_reference_param",
        "parameters cannot contain safe references",
    );
    assert_compile_error(
        "async fn bad() -> i64 { 1 } fn main() -> i64 { await bad(); 0 }",
        "await_in_main",
        "only allowed",
    );
}

#[test]
fn async_factory_result_does_not_reuse_argument_component_layout() {
    assert_compile_error(
        r#"
        use std::task;
        struct Input { tag: i64, callback: fn() -> i64 }
        async fn hold(f: fn() -> i64) -> i64 { f() }
        fn make(input: Input) -> (Future<i64>,) { (hold(input.callback),) }
        fn bad() -> Future<i64> {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            const (result,) = make(Input { tag: 0, callback: cb });
            result
        }
        fn main() -> i64 { 0 }
    "#,
        "async_factory_result_components",
        "cannot return a value containing a reference to a local binding",
    );
}

#[test]
fn async_vector_writes_reach_retained_futures_and_queued_tasks() {
    let scheduling_source = |spawn_before_write: bool| {
        let write = "vec_push(items, f);";
        let spawn = "const queued = task::spawn(fut);";
        let body = if spawn_before_write {
            format!("{spawn}\n        {write}\n        queued")
        } else {
            format!("{write}\n        {spawn}\n        queued")
        };
        format!(
            r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 {{ f }}
        async fn run_all(items: Vec<Future<fn() -> i64>>) -> i64 {{
            await task::yield_now();
            task::spawn(items[0]);
            0
        }}
        fn forward(f: Future<fn() -> i64>) -> i64 {{
            const items: Vec<Future<fn() -> i64>> = vec_new();
            const fut = run_all(items);
            {body};
            0
        }}
        fn main() -> i64 {{
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 {{ *s }};
            const bad = hold(cb);
            forward(bad);
            0
        }}
        "#
        )
    };
    for (source, name) in [
        (scheduling_source(false), "async_vector_write_before_spawn"),
        (scheduling_source(true), "async_vector_write_after_spawn"),
    ] {
        assert_compile_error(
            &source,
            name,
            "cannot schedule a future that borrows a local binding",
        );
    }
    assert_compile_error(
        r#"
        use std::task;
        async fn run_first(items: Vec<fn() -> i64>) -> i64 {
            await task::yield_now();
            items[0]()
        }
        fn bad() -> Future<i64> {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            let items: Vec<fn() -> i64> = vec_new();
            const fut = run_first(items);
            vec_push(items, cb);
            fut
        }
        fn main() -> i64 { 0 }
    "#,
        "async_vector_write_return_future",
        "cannot return a value containing a reference to a local binding",
    );
    assert_compile_error(
        r#"
        use std::task;
        async fn run_first(items: Vec<fn() -> i64>) -> i64 {
            await task::yield_now();
            items[0]()
        }
        fn bad() -> i64 {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            let items: Vec<fn() -> i64> = vec_new();
            const fut = run_first(items);
            task::spawn(fut);
            vec_push(items, cb);
            0
        }
        fn main() -> i64 { bad() }
    "#,
        "async_vector_write_after_spawn_local",
        "cannot schedule a future that borrows a local binding",
    );
}

#[test]
fn async_vector_writes_reach_futures_scheduled_through_wrappers() {
    assert_compile_error(
        r#"
        use std::task;
        async fn run_first(items: Vec<fn() -> i64>) -> i64 {
            await task::yield_now();
            items[0]()
        }
        fn launch(f: Future<i64>) -> i64 { task::spawn(f); 0 }
        fn bad() -> i64 {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            let items: Vec<fn() -> i64> = vec_new();
            const fut = run_first(items);
            launch(fut);
            vec_push(items, cb);
            0
        }
        fn main() -> i64 { bad() }
    "#,
        "async_vector_write_after_wrapper_spawn",
        "cannot schedule a future that borrows a local binding",
    );
    assert_success(
        r#"
        use std::task;
        async fn run_first(items: Vec<fn() -> i64>) -> i64 {
            await task::yield_now();
            items[0]()
        }
        fn launch(f: Future<i64>) -> i64 { task::spawn(f); 0 }
        fn good() -> i64 {
            const cb = fn() -> i64 { 7 };
            let items: Vec<fn() -> i64> = vec_new();
            const fut = run_first(items);
            launch(fut);
            vec_push(items, cb);
            0
        }
        fn main() -> i64 { good() }
    "#,
        "async_vector_write_after_wrapper_spawn_non_borrowing",
        "",
    );
}

#[test]
fn async_vector_writes_extend_retained_storage_and_caller_summaries() {
    assert_compile_error(
        r#"
        use std::task;
        async fn run_first(items: Vec<fn() -> i64>) -> i64 {
            await task::yield_now();
            items[0]()
        }
        async fn run_futures(items: Vec<Future<i64>>) -> i64 {
            await task::yield_now();
            task::spawn(items[0]);
            0
        }
        fn bad() -> i64 {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            let callbacks: Vec<fn() -> i64> = vec_new();
            const nested = run_first(callbacks);
            let futures: Vec<Future<i64>> = vec_new();
            const queued = run_futures(futures);
            task::spawn(queued);
            vec_push(futures, nested);
            vec_push(callbacks, cb);
            0
        }
        fn main() -> i64 { bad() }
    "#,
        "async_vector_write_transitive_retained_storage",
        "cannot schedule a future that borrows a local binding",
    );
    assert_compile_error(
        r#"
        use std::task;
        async fn run_groups(groups: Vec<Vec<fn() -> i64>>) -> i64 {
            await task::yield_now();
            groups[0][0]()
        }
        fn bad() -> i64 {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            let callbacks: Vec<fn() -> i64> = vec_new();
            let groups: Vec<Vec<fn() -> i64>> = vec_new();
            const empty: Vec<fn() -> i64> = vec_new();
            vec_push(groups, empty);
            const queued = run_groups(groups);
            task::spawn(queued);
            groups[0] = callbacks;
            vec_push(callbacks, cb);
            0
        }
        fn main() -> i64 { bad() }
    "#,
        "async_vector_element_assignment_transitive_storage",
        "cannot schedule a future that borrows a local binding",
    );
    assert_compile_error(
        r#"
        use std::task;
        async fn run_first(items: Vec<fn() -> i64>) -> i64 {
            await task::yield_now();
            items[0]()
        }
        async fn run_futures(items: Vec<Future<i64>>) -> i64 {
            await task::yield_now();
            task::spawn(items[0]);
            0
        }
        fn launch(f: Future<i64>) -> i64 { task::spawn(f); 0 }
        fn forward(f: fn() -> i64) -> i64 {
            let callbacks: Vec<fn() -> i64> = vec_new();
            const nested = run_first(callbacks);
            let futures: Vec<Future<i64>> = vec_new();
            const queued = run_futures(futures);
            launch(queued);
            vec_push(futures, nested);
            vec_push(callbacks, f);
            0
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            forward(cb);
            0
        }
    "#,
        "async_vector_write_transitive_caller_summary",
        "cannot schedule a future that borrows a local binding",
    );
}

#[test]
fn async_future_parameter_origins_preserve_borrowed_futures() {
    assert_compile_error(
        r#"
        struct Holder { fut: Future<i64> }
        async fn hold(f: fn() -> i64) -> i64 { f() }
        fn pick(h: &Holder) -> Future<i64> { (*h).fut }
        fn bad() -> Future<i64> {
            let x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            const h = Holder { fut: hold(cb) };
            pick(&h)
        }
        fn main() -> i64 { 0 }
    "#,
        "async_future_parameter_borrowed",
        "cannot return a value containing a reference to a local binding",
    );
    assert_success(
        r#"
        struct Holder { fut: Future<i64> }
        async fn clean() -> i64 { 1 }
        fn pick(h: &Holder) -> Future<i64> { (*h).fut }
        fn main() -> i64 {
            const h = Holder { fut: clean() };
            const copied = pick(&h);
            0
        }
    "#,
        "async_future_parameter_reference_free",
        "",
    );
}

#[test]
fn async_loop_scheduling_converges_to_fixed_point_for_all_loop_forms() {
    let source = |loop_text: &str| {
        format!(
            r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 {{ f }}
        async fn clean() -> fn() -> i64 {{ fn() -> i64 {{ 0 }} }}
        fn launch(f: Future<fn() -> i64>) -> i64 {{ task::spawn(f); 0 }}
        fn forward(f: Future<fn() -> i64>) -> i64 {{
            let current = clean();
            {loop_text}
            0
        }}
        fn main() -> i64 {{
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 {{ *s }};
            const bad = hold(cb);
            forward(bad);
            0
        }}
        "#
        )
    };
    for (loop_text, name) in [
        (
            "let i = 0; while i < 2 { launch(current); current = f; i = i + 1; }",
            "async_loop_schedule_while",
        ),
        (
            "for i in 0..2 { launch(current); current = f; }",
            "async_loop_schedule_for",
        ),
        (
            "for i in [0, 1] { launch(current); current = f; }",
            "async_loop_schedule_for_array",
        ),
        (
            "let i = 0; const done = loop { launch(current); current = f; i = i + 1; if i == 2 { break 0; } }; done;",
            "async_loop_schedule_loop_expr",
        ),
    ] {
        assert_compile_error(
            &source(loop_text),
            name,
            "cannot schedule a future that borrows a local binding",
        );
    }
}

#[test]
fn async_loop_scheduling_rejects_local_borrows_from_back_edges() {
    let source = |loop_text: &str| {
        format!(
            r#"
        use std::task;
        async fn hold(f: fn() -> i64) -> fn() -> i64 {{ f }}
        async fn clean() -> fn() -> i64 {{ fn() -> i64 {{ 0 }} }}
        fn bad() -> i64 {{
            const x = 5;
            const r = &x;
            const cb = fn() -> i64 {{ *r }};
            let current = clean();
            {loop_text}
            0
        }}
        fn main() -> i64 {{ bad() }}
        "#
        )
    };
    for (loop_text, name) in [
        (
            "let i = 0; while i < 2 { task::spawn(current); current = hold(cb); i = i + 1; }",
            "async_loop_local_borrow_while",
        ),
        (
            "for i in 0..2 { task::spawn(current); current = hold(cb); }",
            "async_loop_local_borrow_for",
        ),
        (
            "for i in [0, 1] { task::spawn(current); current = hold(cb); }",
            "async_loop_local_borrow_for_array",
        ),
        (
            "let i = 0; const done = loop { task::spawn(current); current = hold(cb); i = i + 1; if i == 2 { break 0; } }; done;",
            "async_loop_local_borrow_loop_expr",
        ),
        (
            "let other = clean(); let i = 0; while i < 3 { task::spawn(other); other = current; current = hold(cb); i = i + 1; }",
            "async_loop_local_borrow_multiple_transfers",
        ),
        (
            "let i = 0; while i < 2 { task::spawn(current); const x = 5; const r = &x; const cb = fn() -> i64 { *r }; current = hold(cb); i = i + 1; }",
            "async_loop_local_borrow_declared_in_body",
        ),
        (
            "let other = clean(); let i = 0; while i < 2 { for j in 0..2 { task::spawn(other); other = current; } current = hold(cb); i = i + 1; }",
            "async_loop_local_borrow_nested_loops",
        ),
    ] {
        assert_compile_error(
            &source(loop_text),
            name,
            "cannot schedule a future that borrows a local binding",
        );
    }
}

#[test]
fn async_loop_scheduling_tracks_weak_recovered_callbacks() {
    let source = |distinct_fallback: bool| {
        let fallback = if distinct_fallback {
            "const fallback: Vec<fn() -> i64> = vec_new();"
        } else {
            "const fallback = target;"
        };
        format!(
            r#"
        use std::task;
        async fn run_first(items: Vec<fn() -> i64>) -> i64 {{
            await task::yield_now();
            items[0]()
        }}
        async fn clean() -> i64 {{ 0 }}
        fn bad() -> i64 {{
            const x = 5;
            const r = &x;
            const cb = fn() -> i64 {{ *r }};
            let target: Vec<fn() -> i64> = vec_new();
            const weak = weak_new(target);
            {fallback}
            let queued = clean();
            for i in 0..2 {{
                task::spawn(queued);
                const recovered = weak_get(weak, fallback);
                queued = run_first(recovered);
                vec_push(target, cb);
            }}
            0
        }}
        fn main() -> i64 {{ 0 }}
        "#
        )
    };
    for (source, name) in [
        (source(false), "async_loop_weak_recovered_callback"),
        (
            source(true),
            "async_loop_weak_recovered_callback_distinct_fallback",
        ),
    ] {
        assert_compile_error(
            &source,
            name,
            "cannot schedule a future that borrows a local binding",
        );
    }
    if std::env::var("VACAC_TEST_GC").as_deref() != Ok("off") {
        assert_success(
            r#"
        use std::task;
        async fn clean() -> i64 { 0 }
        fn ignore(alive: bool) -> Future<i64> { clean() }
        fn good() -> i64 {
            const x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            let target: Vec<fn() -> i64> = vec_new();
            const weak = weak_new(target);
            let queued = clean();
            for i in 0..2 {
                task::spawn(queued);
                queued = ignore(weak_is_alive(weak));
                vec_push(target, cb);
            }
            0
        }
        fn main() -> i64 { 0 }
    "#,
            "async_loop_weak_liveness_is_reference_free",
            "",
        );
    }
}

#[test]
fn async_loop_scheduling_separates_lambda_captures_from_body_results() {
    assert_compile_error(
        r#"
        use std::task;
        async fn run(callback: fn() -> i64) -> i64 {
            await task::yield_now();
            callback()
        }
        async fn clean() -> i64 { 0 }
        fn bad() -> i64 {
            const x = 5;
            const r = &x;
            const callback = fn() -> i64 { *r };
            let queued = clean();
            for i in 0..2 {
                task::spawn(queued);
                queued = run(fn() -> i64 {
                    const nested = fn() -> i64 { callback() };
                    nested()
                });
            }
            0
        }
        fn main() -> i64 { 0 }
    "#,
        "async_loop_nested_lambda_captures_borrowing_callback",
        "cannot schedule a future that borrows a local binding",
    );
    assert_success(
        r#"
        use std::task;
        async fn run(callback: fn() -> i64) -> i64 {
            await task::yield_now();
            callback()
        }
        async fn clean() -> i64 { 0 }
        fn good() -> i64 {
            let queued = clean();
            for i in 0..2 {
                task::spawn(queued);
                queued = run(fn() -> i64 {
                    const x = 5;
                    const r = &x;
                    const nested = fn() -> i64 { *r };
                    nested()
                });
            }
            0
        }
        fn main() -> i64 { 0 }
    "#,
        "async_loop_nested_lambda_local_borrow_does_not_escape",
        "",
    );
}

#[test]
fn async_fallback_reconstructs_indirect_calls_through_struct_fields() {
    assert_compile_error(
        r#"
        use std::task;
        struct Spawner { run: fn(Future<fn() -> i64>) -> i64 }
        async fn hold(f: fn() -> i64) -> fn() -> i64 { f }
        fn spawner(f: Future<fn() -> i64>) -> i64 {
            task::spawn(f);
            0
        }
        fn main() -> i64 {
            const y = 5;
            const s = &y;
            const cb = fn() -> i64 { *s };
            const bad = hold(cb);
            const spawner_value = Spawner { run: spawner };
            forward(spawner_value, bad);
            0
        }
        fn forward(spawner_value: Spawner, f: Future<fn() -> i64>) -> i64 {
            const broken = 1 + true;
            spawner_value.run(f);
            0
        }
    "#,
        "async_fallback_struct_field_indirect_call",
        "cannot schedule a future that borrows a local binding",
    );
}

#[test]
fn async_loop_scheduling_accepts_non_borrowing_reassignment() {
    assert_success(
        r#"
        use std::task;
        async fn clean() -> fn() -> i64 { fn() -> i64 { 0 } }
        fn ignore(f: fn() -> i64) -> Future<fn() -> i64> { clean() }
        fn good() -> i64 {
            const x = 5;
            const r = &x;
            const cb = fn() -> i64 { *r };
            let current = clean();
            for i in 0..2 {
                task::spawn(current);
                current = clean();
            }
            for i in 0..2 {
                current = ignore(cb);
                task::spawn(current);
            }
            0
        }
        fn main() -> i64 { good() }
    "#,
        "async_loop_non_borrowing_reassignment",
        "",
    );
}
