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

# libjpeg-turbo is built from source and needs cmake and nasm (D-94). build-dmg.sh uses jq.
eval "$(/opt/homebrew/bin/brew shellenv)"
brew install cmake nasm jq

# The workflows pick the Rust version themselves, so this only needs rustup.
curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs |
    sh -s -- -y --profile minimal --default-toolchain stable
# shellcheck source=/dev/null
. "$HOME/.cargo/env"

# run.sh starts the runner from a login shell, which reads this file.
cat >>"$HOME/.bash_profile" <<'EOF'
eval "$(/opt/homebrew/bin/brew shellenv)"
. "$HOME/.cargo/env"
EOF

mkdir -p "$HOME/actions-runner"
cd "$HOME/actions-runner"
curl -fsSL -o runner.tar.gz "$url"
echo "$sha  runner.tar.gz" | shasum -a 256 -c -
tar xzf runner.tar.gz
rm runner.tar.gz
# Saves the PATH above for the runner, which gives it to each job's steps.
./env.sh
