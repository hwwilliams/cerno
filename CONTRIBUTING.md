# Contributing to Cerno

This page says how to report a bug, suggest an idea or send a change to Cerno. The [product page](docs/product.md) says what Cerno does and why, and the [test plan](docs/test-plan.md) says how it's checked. The [state machines page](docs/state-machines.md) describes the states that each part of Cerno moves through.

## Report a bug

Open a [new issue](https://github.com/hwwilliams/cerno/issues/new/choose) and pick the bug form. The form asks what happened, what you expected and the steps that show it. It also has boxes for three things that Cerno writes for you:

- **The system info:** the Copy system info button in Settings › About copies Cerno's version and the system's details. This text holds no folder or file names.
- **A crash report:** Cerno saves one when it hits an internal error. At the next start, a warning says that Cerno saved a report, and its Show in folder button finds it.
- **Lines from the log:** the Show logs button in Settings › About opens the folder of log files.

The form says where each folder is. Issues are public, and crash reports and logs name photos and folders. Read them before you paste them, so you can take out anything you don't want to share. Your home folder already shows as `~`.

## Suggest an idea

Open a [new issue](https://github.com/hwwilliams/cerno/issues/new/choose) and pick the idea form. It asks what you're trying to do, and how you do it today.

## Report a security problem

Don't open a public issue for a security problem. [SECURITY.md](SECURITY.md) says how to report one privately.

## Build Cerno

Cerno builds with stable Rust. It also needs `cmake`, because libjpeg-turbo is built from its source (D-94). On an x86_64 computer, it needs `nasm` as well. A Mac with Apple Silicon doesn't need `nasm`.

Build and run Cerno on a folder of photos:

```sh
cargo build --release
target/release/cerno <folder>
```

## Run the tests

These are the checks that every pull request has to pass:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

While you work, `tools/test.sh` takes the same options as `cargo test`, such as `tools/test.sh -p cerno-app`. It runs every test program, even after one has failed. Then it lists the tests that failed. It also fails when no test matched the name you gave.

On Linux, some window tests draw with Vulkan. A computer with no GPU needs a software driver for them, such as Mesa's (`mesa-vulkan-drivers` on Ubuntu).

Tests marked `#[ignore]` read the owner's sample photos, which aren't in the repo (D-20). They look in `test-photos/` at the repo root, or in the folder that `CERNO_SAMPLES` names with a full path. They stay skipped unless you ask for them with `cargo test -- --ignored`, and GitHub skips them too. The long [kill tests](docs/test-plan.md#kill-tests) are marked `#[ignore]` as well, and run only when `CERNO_KILLS` is set.

### Speed tests

The speed tests time Cerno in a release build. The [test plan](docs/test-plan.md#sample-files) lists each one with its command, and the [speed targets](docs/test-plan.md#speed-targets) say how fast Cerno has to be. Most of them read the owner's sample photos, so they run only where those photos are. The scan test works on any folder of RAF+JPG photos:

```sh
cargo run --release -p cerno-core --example scan_speed -- <folder>
```

On Linux, `tools/speed.py` tells whether your change made Cerno slower than `main`. The test plan says [how to run it and how to read the result](docs/test-plan.md#comparing-a-change-with-main).

A pull request that changes one of the actions in the speed targets gives that result in its description, with the date. If you can't run the speed test it needs, say so in the pull request.

## Send a pull request

Fork the repo and make your change on a branch. When someone who uses Cerno would notice the change, add a line about it to [CHANGELOG.md](CHANGELOG.md):

- The line goes under `## Unreleased`, in the Added, Changed or Fixed list. Add the list's heading, such as `### Fixed`, when it isn't there yet.
- Say what is different for the person using Cerno, in a sentence or two on one line. The update dialog shows the line as plain text, so leave out links and other Markdown.
- A change to the tests, the docs or the code alone needs no line. Neither does a fix to something that no release has yet.

Then open a pull request against `main`. GitHub runs these checks on it:

- **Checks:** the formatting check, clippy and the tests from [Run the tests](#run-the-tests), on Linux. It also runs clippy on the code that only the Mac app builds. A merge needs this check to pass.
- **Mac:** the tests on a Mac. They run on a pull request only while it has the `mac` label. The label goes on when a change touches code that only one system builds, or when it moves, trashes, watches or writes files. A new or updated dependency needs the label too. If your change needs it, say so in the pull request. A pull request with the label has to pass on a Mac before it merges.
- **Notices:** when a change touches `Cargo.lock`, a `Cargo.toml` or the notices, this check makes sure that every dependency's licence can be combined with GPL-3.0 (D-124). The test plan's [licence notices](docs/test-plan.md#licence-notices) section says what to do when it stops.
- **Audit:** when `Cargo.lock` changes, this check looks for dependencies with known vulnerabilities.
- **Fuzz:** when a change touches `fuzz/`, `cerno-core` or the version, this check feeds damaged files to Cerno's file readers for a few minutes. The test plan's [fuzz tests](docs/test-plan.md#fuzz-tests) section says how to run one on your computer.

Keep sample photos out of the repo (D-20). A test that writes, moves or deletes files works on a copy in a temp folder, as the [test plan](docs/test-plan.md#sample-files) describes.

## Licence

Cerno is free software under the GNU General Public License, version 3 or any later version (D-89). A contribution to Cerno comes under the same licence. The full text is in [LICENSE](LICENSE).
