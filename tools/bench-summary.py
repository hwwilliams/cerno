#!/usr/bin/env python3
"""Writes the Benchmarks workflow's summary: a table of each benchmark's instruction count on the
pull request's base and on the pull request, and the change (#233).

    python3 tools/bench-summary.py <gungraun JSON lines> [--benchmarks-changed]

The JSON comes from `cargo bench ... -- --baseline=base --output-format=json`, one benchmark a
line. It holds the base's counts too when the base was benchmarked. `--benchmarks-changed` says
that the pull request changes the benchmarks or the test files, so the two sides didn't run the
same benchmarks.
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
    missing = [name for name, old, _ in rows if old is None]
    if len(missing) == len(rows):
        print(
            "The base wasn't benchmarked: it may have no benchmarks, or they failed. "
            "The step's log says which."
        )
        print()
    elif missing:
        print(
            f"No count on the base for {', '.join(missing)}. A benchmark without one is new or "
            "renamed, or the base's run stopped before it, which the step's log shows."
        )
        print()
    if "--benchmarks-changed" in sys.argv[2:]:
        print(
            "This pull request changes the benchmarks or the files they make, and each side ran "
            "its own. So a change below can come from the benchmarks rather than from Cerno."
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
    # Every benchmark runs some instructions. A count of 0 means Callgrind found nothing to count.
    if not rows or any(new == 0 for _, _, new in rows):
        sys.exit("A benchmark has no count, or counted 0 instructions. Callgrind counted nothing.")


if __name__ == "__main__":
    main()
