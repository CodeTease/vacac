#!/usr/bin/env python3
"""Generate a large, deterministic Vaca program for compile-time benchmarks.

The program repeats one block of declarations UNITS times. Each block has a
struct, an enum with payloads, a generic struct, a trait impl, a closure, a
match with nested patterns, loops, vectors, arrays, and string helpers, so
the lexer, parser, generic and trait resolution, sema, and codegen all scale
with the size of the file. `main` calls every block, so nothing is pruned.

Usage: gen_large.py OUTPUT [UNITS]
"""

import sys

HEADER = """\
use std::str::{str_len, to_string};

trait Score {
    fn score(value: Self) -> i64;
    fn doubled(value: Self) -> i64 {
        <Self as Score>::score(value) * 2
    }
}

struct Pair<T> {
    left: T,
    right: T,
}

fn pick<T>(pair: Pair<T>, first: bool) -> T {
    if first { pair.left } else { pair.right }
}
"""

UNIT = """
struct Item{n} {{
    name: str,
    quantity: i64,
    weights: [i64; 4],
}}

enum Shape{n} {{
    Empty,
    Square(i64),
    Rect(i64, i64),
    Tagged(str, [i64; 2]),
}}

impl Score for Item{n} {{
    fn score(value: Item{n}) -> i64 {{
        value.quantity * {n} + value.weights[0] + value.weights[3]
    }}
}}

fn area{n}(shape: Shape{n}) -> i64 {{
    match shape {{
        Shape{n}::Empty => {{ 0 }},
        Shape{n}::Square(side) => {{ side * side }},
        Shape{n}::Rect(width, height) => {{ width * height }},
        Shape{n}::Tagged(label, [first, second]) => {{ str_len(label) + first * second }},
    }}
}}

fn make_adder{n}(seed: i64) -> fn(i64) -> i64 {{
    let total = seed;
    fn(step: i64) -> i64 {{
        total = total + step;
        total
    }}
}}

fn classify{n}(value: i64) -> i64 {{
    match (value % 3, value % 5) {{
        (0, 0) => {{ 15 }},
        (0, _) => {{ 3 }},
        (_, 0) => {{ 5 }},
        _ => {{ value & 7 }},
    }}
}}

fn run{n}(limit: i64) -> i64 {{
    const items: Vec<Item{n}> = vec_new();
    for i in 0..limit {{
        vec_push(items, Item{n} {{ name: "item" + to_string(i), quantity: i + {n}, weights: [i, i + 1, i + 2, i + 3] }});
    }}
    const adder = make_adder{n}({n});
    let sum = 0;
    let index = 0;
    while index < len(items) {{
        const item = items[index];
        sum = sum + Score::doubled(item) + str_len(item.name);
        sum = sum + adder(classify{n}(index));
        index = index + 1;
    }}
    const shapes = [Shape{n}::Empty, Shape{n}::Square({n}), Shape{n}::Rect(limit, 3), Shape{n}::Tagged("unit{n}", [limit, {n}])];
    for shape in shapes {{
        sum = sum + area{n}(shape);
    }}
    const pair = Pair<i64> {{ left: sum, right: limit }};
    pick(pair, sum % 2 == 0) + str_len(pick(Pair<str> {{ left: "a", right: "bb" }}, false))
}}
"""


def generate(units):
    parts = [HEADER]
    for n in range(units):
        parts.append(UNIT.format(n=n))
    parts.append("\nfn main() -> i64 {\n    let total = 0;\n")
    for n in range(units):
        parts.append(f"    total = total + run{n}(4);\n")
    parts.append("    print_i64(total);\n    0\n}\n")
    return "".join(parts)


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    units = int(sys.argv[2]) if len(sys.argv) == 3 else 200
    with open(sys.argv[1], "w") as output:
        output.write(generate(units))


if __name__ == "__main__":
    main()
