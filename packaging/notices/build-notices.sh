#!/usr/bin/env bash
# Writes the licence notices of everything built into Cerno to target/notices/notices.txt (#24).
# One file covers the Linux and macOS builds, and it comes out the same on either system.
#
# cargo-about lists the crates and their licences. It stops when a crate's licence isn't accepted
# in about.toml. notices.jq checks the list and turns it into text.
#
# Anything cargo-about can't see, such as a font or a C library, has a file in extra/:
#
#   <name>
#   Crate: <name> <version>
#
#   <notice>
#
# A Crate line names a crate the thing is inside, and there can be none or several. A new version of
# the crate then stops the script until someone has read the notice again. A Replaces line does the
# same for a crate that has no licence text of its own, and the notice stands in for it.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

# cargo-about, pinned and checked.
about_version=0.9.3
case $(uname -sm) in
    "Linux x86_64")
        platform=x86_64-unknown-linux-musl
        sha=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4
        ;;
    "Darwin arm64")
        platform=aarch64-apple-darwin
        sha=45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349
        ;;
    *)
        echo "This script runs on x86_64 Linux and on Apple Silicon Macs." >&2
        exit 1
        ;;
esac
# The platforms the release builds are for.
targets=(--target x86_64-unknown-linux-gnu --target aarch64-apple-darwin)

here=packaging/notices
work=target/notices
out=$work/notices.txt
name=cargo-about-$about_version-$platform
archive=$work/$name.tar.gz
mkdir -p "$work"
rm -f "$out"

# macOS has shasum. Its sha256sum, on newer versions, doesn't take the options of the Linux one.
archive_ok() {
    local sum
    [[ -f $archive ]] || return 1
    if [[ $platform == *-apple-darwin ]]; then
        sum=$(shasum -a 256 "$archive")
    else
        sum=$(sha256sum "$archive")
    fi
    [[ ${sum%% *} == "$sha" ]]
}
if ! archive_ok; then
    curl --proto =https --tlsv1.2 --fail --silent --show-error --location --output "$archive" \
        "https://github.com/EmbarkStudios/cargo-about/releases/download/$about_version/$name.tar.gz"
    if ! archive_ok; then
        echo "$archive doesn't have the expected checksum" >&2
        exit 1
    fi
fi
tar -xzf "$archive" -C "$work"

# cargo-about only warns when it can't use a licence file named in about.toml, and then writes
# another text in its place. Any warning stops the script.
"$work/$name/cargo-about" --color never generate --locked --fail --format json "${targets[@]}" \
    --manifest-path crates/cerno-app/Cargo.toml --config "$here/about.toml" \
    --output-file "$work/about.json" 2>&1 | tee "$work/about.log" >&2
if grep -q WARN "$work/about.log"; then
    echo "cargo-about gave a warning, so its list may be wrong" >&2
    exit 1
fi

# The crates cargo itself says go into the app, to compare with cargo-about's list.
cargo tree --locked --package cerno-app --edges normal,build "${targets[@]}" \
    --prefix none --format '{p}' |
    awk 'NF { print $1, substr($2, 2) }' | sort -u >"$work/crates.txt"

# The AppImage runtime isn't a crate, so its version is checked here.
runtime=$(sed -n 's|^runtime_url=.*/download/\([^/]*\)/.*|\1|p' packaging/linux/build-appimage.sh)
if ! grep -qF "release $runtime." "$here/extra/appimage-runtime.txt"; then
    echo "extra/appimage-runtime.txt isn't about release $runtime, which build-appimage.sh uses." >&2
    echo "Read that release's licences, then correct the file." >&2
    exit 1
fi

for file in "$here"/extra/*.txt; do
    jq --null-input --arg file "$file" --rawfile text "$file" '$ARGS.named'
done >"$work/extra.json"

jq --raw-output --from-file "$here/notices.jq" --rawfile tree "$work/crates.txt" \
    --slurpfile extra "$work/extra.json" "$work/about.json" >"$work/notices.tmp"
mv "$work/notices.tmp" "$out"
echo "$out"
