#!/usr/bin/env bash
# Compile the two reviewed CLIs outside the five projects. Never use an implicit 1.x binary.
set -euo pipefail
out=${1:?usage: build_assurance_tools.sh NEW_DIRECTORY}
mkdir -p "$(dirname "$out")"
mkdir "$out"
out=$(cd "$out" && pwd -P)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/gitfab-tools.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never
export CARGO_NET_GIT_FETCH_WITH_CLI=true
export RUSTUP_TOOLCHAIN=1.100.1
if ! rustc --version 2>/dev/null | grep -q '^rustc 1\.100\.1 '; then
    rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --no-self-update
fi
build() {
    local name=$1 revision=$2
    shift 2
    git init -q "$tmp/$name"
    (
        cd "$tmp/$name"
        git fetch --quiet --no-tags --depth=1 "https://github.com/ZhangHanDong/$name.git" "$revision"
        test "$(git rev-parse FETCH_HEAD)" = "$revision"
        git checkout --quiet --detach FETCH_HEAD
        cargo build --locked --bin "$name" --target-dir "$tmp/build" "$@"
        cp "$tmp/build/debug/$name" "$out/"
    )
}
# agent-spec v2.0.0 and the AEL 0.3.0 fork with assurance support.
build agent-spec e67adf8ac8d02f48ddb4f0672847175dffb5dbe8
build ael 9c3dc69c32aa979dd66fb5a4944e28461e6740fe -p ael-cli --no-default-features
"$out/agent-spec" --version
"$out/ael" assurance --evidence-schema >/dev/null
