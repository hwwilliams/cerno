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
# Cargo builds libjpeg-turbo again only when its build script asks, and the script doesn't watch CC
# or CFLAGS. So this script writes the flags it builds with to fuzz/target/c-flags. When they
# differ, or the file is missing, it has Cargo remove its copy of libjpeg-turbo, which a build
# without this script or with other flags made.
#
# The sanitizer can't check libjpeg-turbo's assembly code. JSIMD_FORCENONE=1 makes libjpeg-turbo
# run its C code in place of the assembly while the fuzz test runs.
#
# NIGHTLY, when set, names the nightly toolchain, as in the Fuzz workflow.
set -euo pipefail

cd "$(dirname "$0")/.."

toolchain=${NIGHTLY:-nightly}
export CC=clang
export CFLAGS="-fsanitize=address -fsanitize=fuzzer-no-link"
export JSIMD_FORCENONE=1

stamp=fuzz/target/c-flags
if [[ ! -f $stamp || $(<"$stamp") != "$CC $CFLAGS" ]]; then
    cargo +"$toolchain" clean --manifest-path fuzz/Cargo.toml --package turbojpeg-sys
    mkdir -p fuzz/target
    echo "$CC $CFLAGS" >"$stamp"
fi

exec cargo +"$toolchain" fuzz "$@"
