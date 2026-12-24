#!/usr/bin/env bash
# Runs cargo-fuzz with the C code checked too (#238). Pass it cargo-fuzz's own arguments:
#   fuzz/fuzz.sh run jpeg -- -max_total_time=600
#
# cargo-fuzz builds the Rust code with AddressSanitizer and libFuzzer's coverage. The C code that
# build scripts compile, such as libjpeg-turbo (D-66), gets the sanitizer from the cc crate, but
# not the coverage, so the fuzzer can't tell which of libjpeg-turbo's code an input reached. The
# cmake and cc crates take the C compiler and its flags from CC and CFLAGS. This script sets both
# for the fuzz build alone, with clang, since gcc can't make libFuzzer's coverage.
#
# Cargo builds libjpeg-turbo again only when a variable that its build script watches changes, and
# CC and CFLAGS aren't among them. TURBOJPEG_SOURCE is, so setting it to "vendor", which is already
# what the build does, makes Cargo rebuild a copy left from a build without this script.
#
# The sanitizer can't check libjpeg-turbo's assembly code. JSIMD_FORCENONE=1 makes libjpeg-turbo
# run its C code in place of the assembly while the fuzz test runs.
#
# NIGHTLY, when set, names the nightly toolchain, as in the Fuzz workflow.
set -euo pipefail

cd "$(dirname "$0")/.."

export CC=clang
export CFLAGS="-fsanitize=address -fsanitize=fuzzer-no-link"
export TURBOJPEG_SOURCE=vendor
export JSIMD_FORCENONE=1

exec cargo +"${NIGHTLY:-nightly}" fuzz "$@"
