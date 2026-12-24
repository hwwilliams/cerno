#!/usr/bin/env python3
"""Writes the Benchmarks workflow's summary: a table of each benchmark's instruction count on the
pull request's base and on the pull request, and the change (#233).

    python3 tools/bench-summary.py <gungraun JSON lines>

The JSON comes from `cargo bench ... -- --baseline=base --output-format=json`, one benchmark a
line. It holds the base's counts too when the base was benchmarked.
"""

import json
import sys


def counts(path):
    """Each benchmark's name, and its instruction counts on the base and the pull request."""
    with open(path, encoding="utf-8") as lines:
        for line in lines:
            if not line.startswith("{"):
                continue
            bench = json.loads(line)
            ir = bench["profiles"][0]["data"]["total"]["metrics"]["Ir"]["values"]
            yield f"{bench['function_name']} {bench['id']}", ir.get("old"), ir["new"]


def change(old, new):
    if old is None:
        return ""
    text = f"{(new - old) / old:+.2%}"
    # A change that rounds to nothing has no sign.
    return "0.00%" if text in ("+0.00%", "-0.00%") else text


def main():
    rows = list(counts(sys.argv[1]))
    print("## Instruction counts")
    print()
    if all(old is None for _, old, _ in rows):
        print(
            "The base wasn't benchmarked: it may have no benchmarks, or they failed. "
            "The step's log says which."
        )
        print()
    print(
        "Callgrind's count of the instructions each benchmark ran. Two runs on one commit "
        "give counts within 1% of each other. The test plan's Benchmarks section describes "
        "each one."
    )
    print()
    print("| Benchmark | Base | Pull request | Change |")
    print("|---|--:|--:|--:|")
    for name, old, new in rows:
        before = "" if old is None else f"{old:,}"
        print(f"| {name} | {before} | {new:,} | {change(old, new)} |")


if __name__ == "__main__":
    main()
