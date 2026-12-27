#!/usr/bin/env python3
"""Tells whether a change made Cerno slower, on whichever Linux computer it runs (#337).

    tools/speed.py                            every speed test, this checkout against main
    tools/speed.py scroll_speed thumb_speed   only these
    tools/speed.py --base <commit> --runs 7

It builds the speed tests twice, from the base commit and from this checkout, and runs the two in
turn on the same computer. So the computer's own speed cancels out, and no recorded number is
needed. The base is where this branch left origin/main, unless `--base` names another commit.

A run counts only while the rest of the computer is quiet. The script waits for that before each
run, and repeats a run that other work disturbed. A test stops early once more runs can't change its
result.

A number counts as slower when it's worse in every run of this checkout than in every run of the
base, and the medians differ by 10% or more. So does a test that fails in every run of this checkout
and in none of the base. A test may fail its own time limit on a slow computer, on both sides, and
its numbers still count.

The exit code is 0 when nothing got slower, 1 when something did, and 2 when it can't tell.
"""

import argparse
import fcntl
import filecmp
import json
import os
import re
import resource
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parent.parent
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
# Both sides are built from the same folder, one after the other, because a program holds the path
# it was built from. From two folders, the same code gave frames up to 14% slower on one side.
SOURCE = TARGET / "speed" / "source"
BUILD = TARGET / "speed" / "build"
PROGRAMS = TARGET / "speed" / "programs"

# How much of the whole computer's processor time other programs may take during a run, in percent.
MOST_OTHERS = 5
QUIET_SECONDS = 3
TRIES = 4
# A smaller change than this in a median, in percent, is within what chance gives.
MARGIN = 10

NUMBER = r"([\d.]+)"
TIME = r"([\d.]+(?:µs|ms|s))"


def frames(line, name):
    """The numbers of a test that times the window's frames. The worst frame is left out, because it
    varies by a third from run to run."""
    pattern = rf"^{line}.*frames: median {NUMBER} ms, p99 {NUMBER} ms"
    return pattern, [f"{name}, median, ms", f"{name}, 99%, ms"]


def pace(line):
    pattern = rf"^{re.escape(line)}: {NUMBER}/\d+ shown at once .*median {NUMBER} ms"
    return pattern, [f"{line}, shown at once", f"{line}, median wait, ms"]


def held(line):
    pattern = rf"^{re.escape(line)}, held key: .*\({NUMBER} photos/s\)"
    return pattern, [f"{line}, held key, photos/s"]


def opened(line):
    pattern = rf"^{line}: first screen {NUMBER} ms, every photo's details {NUMBER} ms"
    return pattern, [f"{line}, first screen, ms", f"{line}, details, ms"]


def thumbs(line):
    pattern = rf"^{line}: .*median {TIME} on one thread, {NUMBER} a second"
    return pattern, [f"{line}, one thread, ms", f"{line}, all threads, a second"]


def develops(line):
    return rf"^{line}: .*median {TIME},", [f"{line}, ms"]


# What each test prints: a pattern, and a name for each number it finds. A name that ends in "ms" is
# a time, where less is better. More of anything else is better.
TESTS = {
    "open_speed": [
        opened("From the disk"),
        opened("From memory"),
        opened("With the cache filled"),
    ],
    "step_speed": [
        pace("Fit, H off"),
        held("Fit, H off"),
        pace("Fit, H on"),
        held("Fit, H on"),
        pace("100% zoom, H on"),
        pace("100% zoom, H off"),
    ],
    "scroll_speed": [frames("", "Scroll")],
    "copy_speed": [frames("Strip:", "Strip"), frames("Grid:", "Grid")],
    "export_speed": [
        frames("", "Export"),
        (rf"exported in .*\({NUMBER} a second\)", ["Export, photos a second"]),
    ],
    "thumb_speed": [thumbs("JPEG preview"), thumbs("RAF preview")],
    "develop_speed": [develops("soft"), develops("sharp")],
}
# These are examples of cerno-core. The others are tests of cerno-app.
EXAMPLES = {"thumb_speed", "develop_speed"}


def give_up(why):
    print(why, file=sys.stderr)
    sys.exit(2)


def git(*args):
    done = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)
    if done.returncode:
        give_up(f"git {' '.join(args)} failed: {done.stderr.strip()}")
    return done.stdout.strip()


def write_base(commit):
    """Writes the files of `commit` to the source folder. Each one is new to Cargo, so it never
    takes the other side's build for this one's."""
    now = time.time()

    def as_new(file, path):
        return tarfile.data_filter(file, path).replace(mtime=now, deep=False)

    archive = subprocess.Popen(["git", "archive", commit], cwd=ROOT, stdout=subprocess.PIPE)
    with tarfile.open(fileobj=archive.stdout, mode="r|") as files:
        files.extractall(SOURCE, filter=as_new)
    if archive.wait():
        give_up(f"git archive {commit} failed")


def write_change():
    """Writes this checkout's files to the source folder, with the edits not committed yet."""
    listed = git("ls-files", "-z", "--cached", "--others", "--exclude-standard")
    for name in filter(None, listed.split("\0")):
        # A file deleted since the last commit is still listed.
        if (ROOT / name).is_file():
            (SOURCE / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, SOURCE / name)


def build_base(commit, names):
    """The base's programs. They're kept from the last time when the commit, the tests and Rust are
    the same."""
    rust = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    folder = PROGRAMS / "base"
    made_from = folder / "made-from.json"
    wanted = [commit, rust, sorted(names)]
    if made_from.is_file() and json.loads(made_from.read_text(encoding="utf-8")) == wanted:
        return {name: folder / name for name in names}
    shutil.rmtree(folder, ignore_errors=True)
    programs = build("base", lambda: write_base(commit), names)
    made_from.write_text(json.dumps(wanted), encoding="utf-8")
    return programs


def build(side, write, names):
    """Builds the tests and examples of one side, and gives each one's program."""
    shutil.rmtree(SOURCE, ignore_errors=True)
    SOURCE.mkdir(parents=True)
    write()
    programs = {}
    for package, kind, wanted in [
        ("cerno-app", "test", [name for name in names if name not in EXAMPLES]),
        ("cerno-core", "example", [name for name in names if name in EXAMPLES]),
    ]:
        if not wanted:
            continue
        # `cargo test` would build an example as a program of tests, and it has none.
        action = ["test", "--no-run"] if kind == "test" else ["build"]
        command = ["cargo", *action, "--release", "--locked", "-p", package]
        command += ["--message-format=json-render-diagnostics"]
        command += [part for name in wanted for part in (f"--{kind}", name)]
        environment = os.environ | {"CARGO_TARGET_DIR": str(BUILD)}
        done = subprocess.run(
            command, cwd=SOURCE, env=environment, stdout=subprocess.PIPE, text=True
        )
        if done.returncode:
            give_up(f"The {side} doesn't build.")
        for line in done.stdout.splitlines():
            message = json.loads(line) if line.startswith("{") else {}
            name = message.get("target", {}).get("name")
            if message.get("executable") and name in wanted:
                # The other side's build replaces the program, so this side keeps a copy.
                programs[name] = PROGRAMS / side / name
                programs[name].parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(message["executable"], programs[name])
    return programs


def busy_seconds():
    """The processor time that all programs have taken since the computer started."""
    fields = Path("/proc/stat").read_text(encoding="ascii").split("\n", 1)[0].split()[1:9]
    user, nice, system, _idle, _wait, irq, softirq, steal = map(int, fields)
    return (user + nice + system + irq + softirq + steal) / os.sysconf("SC_CLK_TCK")


def own_seconds():
    """The processor time that the runs so far have taken."""
    used = resource.getrusage(resource.RUSAGE_CHILDREN)
    return used.ru_utime + used.ru_stime


def share(seconds, elapsed):
    """`seconds` of processor time as a part of all that the computer had, in percent."""
    return seconds / elapsed / os.cpu_count() * 100


def wait_for_quiet(minutes):
    """Waits until other programs leave the computer alone. Gives up after `minutes`."""
    deadline = time.monotonic() + minutes * 60
    said = False
    quiet = 0
    while quiet < QUIET_SECONDS:
        before, start = busy_seconds(), time.monotonic()
        time.sleep(1)
        others = share(busy_seconds() - before, time.monotonic() - start)
        quiet = quiet + 1 if others < MOST_OTHERS else 0
        if quiet == 0 and not said:
            print(f"  Waiting: other programs take {others:.0f}% of the processor.", flush=True)
            said = True
        if time.monotonic() > deadline:
            give_up(f"Can't tell: the computer was never quiet for {minutes} minutes.")


def number(text):
    """A number that a test printed, in milliseconds when it's a time with its unit."""
    value, unit = re.fullmatch(r"([\d.]+)(\D*)", text).groups()
    return float(value) * {"µs": 0.001, "s": 1000}.get(unit, 1)


def read(name, output):
    """Each number that the test printed, by name. A test that prints one more than once gives the
    median."""
    numbers = {}
    for pattern, names in TESTS[name]:
        for match in re.finditer(pattern, output, re.MULTILINE):
            for what, value in zip(names, match.groups()):
                numbers.setdefault(what, []).append(number(value))
    return {what: median(values) for what, values in numbers.items()}


def run(name, program, samples):
    """Runs one test. Gives its numbers, what made it fail, and how much of the processor other
    programs took, in percent."""
    # What the run before wrote reaches the disk now, and not during this run. Then the samples are
    # read once, so that no run waits for one that has dropped out of memory.
    os.sync()
    for sample in samples.iterdir():
        if sample.is_file():
            sample.read_bytes()
    command = [program, str(samples)] if name in EXAMPLES else [program, "--ignored", "--nocapture"]
    environment = os.environ | {"CERNO_SAMPLES": str(samples)}
    busy, own, start = busy_seconds(), own_seconds(), time.monotonic()
    done = subprocess.run(
        command, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True
    )
    elapsed = time.monotonic() - start
    others = share(busy_seconds() - busy - (own_seconds() - own), elapsed)
    with (TARGET / "speed-output.txt").open("a", encoding="utf-8") as output:
        print(f"== {program}, others {others:.1f}%", done.stdout, sep="\n", file=output)
    failure = None
    if done.returncode:
        said = re.search(r"panicked at .*:\n(.*)", done.stdout)
        failure = said[1] if said else f"it ended with exit code {done.returncode}"
    return read(name, done.stdout), failure, others


def quiet_run(name, program, samples, minutes):
    """Runs one test until other work leaves a run alone."""
    for _ in range(TRIES):
        wait_for_quiet(minutes)
        numbers, failure, others = run(name, program, samples)
        if others < MOST_OTHERS:
            return numbers, failure
        print(f"  Left out a run: other programs took {others:.0f}% of the processor.", flush=True)
    give_up(f"Can't tell: other programs disturbed {TRIES} runs of {name} one after another.")


def overlap(base, change):
    """Whether some run of the change was no worse, and some run no better, than one of the base."""
    return max(base) >= min(change) and max(change) >= min(base)


def is_settled(numbers, failures, runs):
    """Whether more runs can't change the result: no number has all its runs on one side of the
    other's, and the change isn't alone in failing every run."""
    if len(failures["change"]) == runs and not failures["base"]:
        return False
    for what in numbers["base"][0].keys() & numbers["change"][0].keys():
        base, change = values(numbers, what)
        if not overlap(base, change):
            return False
    return True


def values(numbers, what):
    """What each run of the base gave for one number, and each run of the change."""
    return [[run[what] for run in runs if what in run] for runs in numbers.values()]


def verdict(what, base, change):
    """The change in the median, in percent, and whether every run of the change was slower, or
    faster, than every run of the base."""
    less_is_better = what.endswith("ms")
    old, new = median(base), median(change)
    percent = (new - old) / old * 100 if old else float("inf") if new else 0.0
    if abs(percent) < MARGIN:
        return percent, "same"
    if overlap(base, change):
        return percent, "same"
    return percent, "SLOWER" if (new > old) == less_is_better else "faster"


def spread(values):
    return f"{median(values):.4g} ({min(values):.4g} to {max(values):.4g})"


def main():
    options = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    options.add_argument("tests", nargs="*", metavar="test", help=", ".join(TESTS))
    options.add_argument("--base", help="the commit to compare with")
    options.add_argument("--runs", type=int, default=5, help="most runs of each side (5)")
    options.add_argument("--wait", type=int, default=60, help="minutes to wait for quiet (60)")
    given = options.parse_args()
    if sys.platform != "linux":
        give_up("This works only on Linux, which says how busy other programs keep the computer.")
    names = given.tests or list(TESTS)
    if unknown := [name for name in names if name not in TESTS]:
        options.error(f"no speed test is called {', '.join(unknown)}")
    if given.runs < 4:
        options.error("with fewer than 4 runs, chance alone makes numbers look slower")
    samples = Path(os.environ.get("CERNO_SAMPLES", ROOT / "test-photos"))
    if not samples.is_dir():
        give_up(f"No sample photos at {samples}. Set CERNO_SAMPLES to their folder's full path.")
    if given.base:
        commit = git("rev-parse", "--verify", f"{given.base}^{{commit}}")
    else:
        commit = git("merge-base", "origin/main", "HEAD")

    # Two of these scripts at once would disturb each other for good.
    lock = open(Path(tempfile.gettempdir()) / f"cerno-speed-{os.getuid()}.lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("Waiting for another run of this script to end.", flush=True)
        fcntl.flock(lock, fcntl.LOCK_EX)

    print(f"Building the base, {commit[:12]}, and this checkout.", flush=True)
    sides = {
        "base": build_base(commit, names),
        "change": build("change", write_change, names),
    }
    (TARGET / "speed-output.txt").unlink(missing_ok=True)
    slower, unknown = [], []
    for name in names:
        print(f"\n{name}", flush=True)
        if filecmp.cmp(sides["base"][name], sides["change"][name], shallow=False):
            print("  Both sides are the same program, so there's nothing to compare.")
            continue
        numbers = {side: [] for side in sides}
        failures = {side: [] for side in sides}
        for turn in range(given.runs):
            # Each side goes first in turn, so a computer that warms up slows both the same.
            for side in list(sides)[:: 1 if turn % 2 == 0 else -1]:
                found, failure = quiet_run(name, sides[side][name], samples, given.wait)
                numbers[side].append(found)
                if failure:
                    failures[side].append(failure)
            if turn > 0 and is_settled(numbers, failures, turn + 1):
                break
        for side, said in failures.items():
            if said:
                print(f"  {side}: failed {len(said)} of {len(numbers[side])} runs. {said[0]}")
        if len(failures["change"]) == len(numbers["change"]) and not failures["base"]:
            slower.append(f"{name} fails in every run now")
        for what in [what for _, whats in TESTS[name] for what in whats]:
            base, change = values(numbers, what)
            if not base or not change:
                unknown.append(f"{name}: {what}")
                continue
            percent, result = verdict(what, base, change)
            print(f"  {what}: {spread(base)} -> {spread(change)}, {percent:+.1f}%  {result}")
            if result == "SLOWER":
                slower.append(f"{name}: {what}")
    print()
    if unknown:
        print("Can't tell, because a side gave no number: " + "; ".join(unknown))
        print(f"What each run printed is in {TARGET}/speed-output.txt.")
    if slower:
        print("Slower: " + "; ".join(slower))
    elif not unknown:
        print("Nothing got slower.")
    sys.exit(1 if slower else 2 if unknown else 0)


if __name__ == "__main__":
    main()
