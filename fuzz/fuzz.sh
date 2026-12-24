#!/usr/bin/env bash
# Runs cargo-fuzz with the C code checked too (#238). Pass it cargo-fuzz's own arguments:
#   fuzz/fuzz.sh run jpeg -- -max_total_time=600
#
# cargo-fuzz builds the Rust code with AddressSanitizer and libFuzzer's coverage. The C code that
# build scripts compile, such as libjpeg-turbo (D-66), gets the sanitizer from the cc crate, but
# not the coverage, so the fuzzer can't tell which of libjpeg-turbo's code an input reached. The
# cmake and cc crates take the C compiler and its flags from CC and CFLAGS. This script sets both
# for the fuzz build alone, with clang, since gcc can't make libFuzzer's coverage. CFLAGS names the
# sanitizer as well, so the C code keeps it if the cc crate stops adding it.
#
# Cargo runs libjpeg-turbo's build again only when something it watches changes, and CC and
# CFLAGS aren't among those things. RUSTFLAGS is, and cargo-fuzz adds it to its own flags. So the
# script puts a hash of the compiler and its flags in RUSTFLAGS, and a change to them, or a build
# without this script, makes Cargo build libjpeg-turbo again.
#
# The sanitizer can't check libjpeg-turbo's assembly code. JSIMD_FORCENONE=1 makes libjpeg-turbo
# run its C code in place of the assembly while the fuzz test runs.
#
# Run it from the repository's root, as cargo-fuzz itself is run. NIGHTLY, when set, names the
# nightly toolchain, as in the Fuzz workflow.
set -euo pipefail

export CC=clang
export CFLAGS="-fsanitize=address -fsanitize=fuzzer-no-link"
export JSIMD_FORCENONE=1

hash=$(echo "$CC $CFLAGS" | cksum | cut -d " " -f 1)
export RUSTFLAGS="${RUSTFLAGS:-} --cfg cerno_fuzz_c=\"$hash\""

exec cargo +"${NIGHTLY:-nightly}" fuzz "$@"
