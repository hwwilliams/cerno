#!/usr/bin/env python3
"""Writes the Mutation tests workflow's summary: how many changes the tests caught, and each change
they missed or that timed out, with its file and line (#157, D-170).

    python3 tools/mutants-summary.py <mutants.out folder>

cargo-mutants writes the folder, with `outcomes.json` in it. When the pull request changes no line
that cargo-mutants can change, it writes no folder.
"""

import json
import os
import sys
from pathlib import Path

# cargo-mutants' names for the results.
CAUGHT = "CaughtMutant"
MISSED = "MissedMutant"
TIMEOUT = "Timeout"
UNVIABLE = "Unviable"


def link(file, line):
    """The file and line as a link to the commit the run tested, or as text outside GitHub."""
    text = f"{Path(file).name}:{line}"
    server = os.environ.get("GITHUB_SERVER_URL")
    repo = os.environ.get("GITHUB_REPOSITORY")
    sha = os.environ.get("GITHUB_SHA")
    if not (server and repo and sha):
        return f"`{file}:{line}`"
    return f"[{text}]({server}/{repo}/blob/{sha}/{file}#L{line})"


def change(mutant):
    """What cargo-mutants changed, from the mutant's name, which starts with its file and place."""
    name = mutant["name"]
    start = mutant["span"]["start"]
    prefix = f"{mutant['file']}:{start['line']}:{start['column']}: "
    text = name[len(prefix) :] if name.startswith(prefix) else name
    # A | would end the table's cell, even inside code.
    return "`" + text.replace("|", "\\|") + "`"


def table(mutants):
    print("| Where | Change |")
    print("|---|---|")
    for mutant in mutants:
        print(f"| {link(mutant['file'], mutant['span']['start']['line'])} | {change(mutant)} |")
    print()


def main():
    print("## Mutation tests")
    print()
    outcomes_path = Path(sys.argv[1]) / "outcomes.json"
    if not outcomes_path.exists():
        print("This pull request changes no line of cerno-core that cargo-mutants can change.")
        return
    with open(outcomes_path, encoding="utf-8") as file:
        outcomes = json.load(file)

    results = {}
    for outcome in outcomes["outcomes"]:
        scenario = outcome["scenario"]
        if scenario == "Baseline":
            if outcome["summary"] != "Success":
                print(
                    "cerno-core's tests failed before any change was made, so no change was "
                    "tested. The step's log says which tests failed."
                )
                return
            continue
        results.setdefault(outcome["summary"], []).append(scenario["Mutant"])

    caught, missed, timeout, unviable = (
        results.get(k, []) for k in (CAUGHT, MISSED, TIMEOUT, UNVIABLE)
    )
    tested = len(caught) + len(missed) + len(timeout) + len(unviable)
    print(
        f"cargo-mutants made {tested} changes to the lines this pull request touched. The tests "
        f"caught {len(caught)}, missed {len(missed)} and timed out on {len(timeout)}. "
        f"Of the rest, {len(unviable)} didn't build."
    )
    print()
    if outcomes.get("end_time") is None or tested < outcomes["total_mutants"]:
        print(
            f"The run stopped after {tested} of its {outcomes['total_mutants']} changes, so the "
            "lists below may be short."
        )
        print()
    if missed:
        print("### Missed")
        print()
        print(
            "Every test passed with each change below, so no test checks what that line does. "
            "A test that fails with the change closes the gap."
        )
        print()
        table(missed)
    if timeout:
        print("### Timed out")
        print()
        print(
            "The tests ran past their time limit with each change below. A change that makes a "
            "loop endless is caught this way. Run the tests with the change by hand before you "
            "count it as caught, since a slow runner can time out too."
        )
        print()
        table(timeout)
    if not missed and not timeout:
        print("The tests caught every change that built.")


if __name__ == "__main__":
    main()
