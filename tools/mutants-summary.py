#!/usr/bin/env python3
"""Writes the Mutation tests workflow's summary: how many changes the tests caught, and each change
they missed or that timed out, with its file and line (#157, D-170).

    python3 tools/mutants-summary.py <mutants.out folder> [--run-failed]

cargo-mutants writes the folder. `mutants.json` in it lists every change it will make, before it
starts, and `outcomes.json` holds the result of each one it has tested. When the pull request changes no line
that cargo-mutants can change, it stops before it writes either file. `--run-failed` says that
cargo-mutants' step failed, so a missing file means it stopped before it tested anything.
"""

import json
import os
import sys
from pathlib import Path

# Where GitHub shows the files of the commit the run tested. Empty outside GitHub.
COMMIT_URL = (
    "{GITHUB_SERVER_URL}/{GITHUB_REPOSITORY}/blob/{GITHUB_SHA}".format(**os.environ)
    if all(os.environ.get(k) for k in ("GITHUB_SERVER_URL", "GITHUB_REPOSITORY", "GITHUB_SHA"))
    else ""
)


NOTHING_TO_CHANGE = "This pull request changes no line of cerno-core that cargo-mutants can change."


def link(file, line):
    """The file and line as a link to the commit the run tested, or as text outside GitHub."""
    if not COMMIT_URL:
        return f"`{file}:{line}`"
    return f"[{Path(file).name}:{line}]({COMMIT_URL}/{file}#L{line})"


def change(mutant):
    """What cargo-mutants changed, from the mutant's name, which starts with its file and place."""
    name = mutant["name"]
    start = mutant["span"]["start"]
    prefix = f"{mutant['file']}:{start['line']}:{start['column']}: "
    text = name[len(prefix) :] if name.startswith(prefix) else name
    # A | would end the table's cell, even inside code.
    return "`" + text.replace("|", "\\|") + "`"


def section(title, about, mutants):
    """A heading, what its changes mean, and a table of them. Nothing when there are none."""
    if not mutants:
        return
    print(f"### {title}")
    print()
    print(about)
    print()
    print("| Where | Change |")
    print("|---|---|")
    for mutant in mutants:
        print(f"| {link(mutant['file'], mutant['span']['start']['line'])} | {change(mutant)} |")
    print()


def main():
    print("## Mutation tests")
    print()
    folder = Path(sys.argv[1])
    outcomes_path = folder / "outcomes.json"
    if not outcomes_path.exists():
        # mutants.json without outcomes.json is a run stopped before its first result.
        if "--run-failed" in sys.argv[2:] or (folder / "mutants.json").exists():
            print("cargo-mutants stopped before it tested any change. The step's log says why.")
        else:
            print(NOTHING_TO_CHANGE)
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

    # cargo-mutants' names for the results.
    caught, missed, timeout, unviable = (
        results.get(k, []) for k in ("CaughtMutant", "MissedMutant", "Timeout", "Unviable")
    )
    tested = sum(map(len, results.values()))
    # outcomes.json counts only the changes tested so far.
    with open(folder / "mutants.json", encoding="utf-8") as file:
        total = len(json.load(file))
    if total == 0:
        print(NOTHING_TO_CHANGE)
        return
    print(
        f"cargo-mutants made {tested} changes to the lines this pull request touched. The tests "
        f"caught {len(caught)}, missed {len(missed)} and timed out on {len(timeout)}. "
        f"Of the rest, {len(unviable)} didn't build."
    )
    print()
    if tested < total:
        print(
            f"The run stopped after {tested} of its {total} changes, so the "
            "lists below may be short."
        )
        print()
    section(
        "Missed",
        "Every test passed with each change below, so no test checks what that line does. "
        "A test that fails with the change closes the gap.",
        missed,
    )
    section(
        "Timed out",
        "The tests ran past their time limit with each change below. A change that makes a loop "
        "endless is caught this way. Run the tests with the change by hand before you count it "
        "as caught, since a slow runner can time out too.",
        timeout,
    )
    if not missed and not timeout and tested == total:
        print("The tests caught every change that built.")


if __name__ == "__main__":
    main()
