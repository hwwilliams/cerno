# Contributing to Cerno

This page says how to report a bug, suggest an idea or send a change to Cerno. The [product page](docs/product.md) says what Cerno does and why, and the [test plan](docs/test-plan.md) says how it's checked. The [state machines page](docs/state-machines.md) describes the states that each part of Cerno moves through.

## Report a bug

Open a [new issue](https://github.com/hwwilliams/cerno/issues/new/choose) and pick the bug form, which explains each of its boxes. Issues are public, and crash reports and logs name photos and folders. Read them before you paste them, so you can take out anything you don't want to share.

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
- A change to the tests, the docs or the code alone needs no line. Neither does a fix to something that no release has yet. If the fix makes a line under `## Unreleased` wrong, correct that line.

Then open a pull request against `main`. GitHub runs these checks on it:

- **Checks:** the checks from [Run the tests](#run-the-tests), on Linux. A merge needs them to pass.
- **Mac:** the tests on a Mac, while the pull request has the `mac` label. The test plan says [which changes need it](docs/test-plan.md#automated-tests). If yours does, say so in the pull request. A pull request with the label has to pass on a Mac before it merges.
- **Notices:** whether each dependency's licence can be combined with GPL-3.0 ([licence notices](docs/test-plan.md#licence-notices)).
- **Audit:** whether a dependency has a known problem ([the dependency check](docs/test-plan.md#the-dependency-check)).
- **Fuzz:** damaged files for Cerno's file readers ([fuzz tests](docs/test-plan.md#fuzz-tests)).

Keep sample photos out of the repo (D-20). A test that writes, moves or deletes files works on a copy in a temp folder, as the [test plan](docs/test-plan.md#sample-files) describes.

## Licence

Cerno is free software under the GNU General Public License, version 3 or any later version (D-89). A contribution to Cerno comes under the same licence. The full text is in [LICENSE](LICENSE).
