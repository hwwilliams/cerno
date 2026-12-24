#!/usr/bin/env bash
# Runs inside the VM that build-image.sh makes, and adds what Cerno's Mac jobs need (D-166).
# Takes the runner download's URL and its SHA-256 checksum.
set -euo pipefail

url=$1
sha=$2

# The Command Line Tools have the linker and the macOS SDK that Cerno builds with.
if ! xcrun --show-sdk-path >/dev/null; then
    echo "The base image has no Command Line Tools." >&2
    exit 1
fi

# Puts Homebrew's tools and Rust on the PATH, for this script and for the login shell that run.sh
# starts the runner from.
cat >>"$HOME/.bash_profile" <<'EOF'
eval "$(/opt/homebrew/bin/brew shellenv)"
if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
EOF
# shellcheck source=/dev/null
. "$HOME/.bash_profile"

# libjpeg-turbo is built from source and needs cmake and nasm (D-94). build-dmg.sh uses jq.
# Captare's text recognition test needs tesseract, and its bundle.sh draws the app icon with
# librsvg's rsvg-convert (#280). Each job gets a new VM, so installing them per job would take minutes.
brew install cmake nasm jq tesseract librsvg

# The workflows pick the Rust version themselves, so this only needs rustup.
curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs |
    sh -s -- -y --profile minimal --default-toolchain stable
# shellcheck source=/dev/null
. "$HOME/.cargo/env"

mkdir -p "$HOME/actions-runner"
cd "$HOME/actions-runner"
curl --proto '=https' --tlsv1.2 --connect-timeout 10 --max-time 900 -fsSL -o runner.tar.gz "$url"
echo "$sha  runner.tar.gz" | shasum -a 256 -c -
tar xzf runner.tar.gz
rm runner.tar.gz
# Saves the PATH above in the runner's own .path file, which it gives to each job's steps.
./env.sh
