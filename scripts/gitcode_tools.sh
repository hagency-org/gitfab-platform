#!/usr/bin/env bash
# Bootstrap an isolated, pinned Linux runner. No changes to the user's rustup.
set -euo pipefail
set +x
job_token=${GITFAB_CACHE_TOKEN:-}
unset GITFAB_CACHE_TOKEN
export GIT_TERMINAL_PROMPT=0 GIT_HTTP_LOW_SPEED_LIMIT=1024 GIT_HTTP_LOW_SPEED_TIME=45
export CARGO_HTTP_TIMEOUT=45 CARGO_NET_RETRY=2 CARGO_BUILD_JOBS=1
root=$(pwd -P)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
test "$(uname -sm)" = 'Linux x86_64'
test ! -e target/assurance-bin
mkdir -p target
pin=a5d8ead95d3960f35d9b6a84057e7ea057ed47c91e805211bb1db90f7fa48199
asset=gitfab-assurance-linux-x86_64.tar.xz
curl_opts=(--proto '=https' --proto-redir '=https' -fsSL --connect-timeout 10 --speed-limit 4096 --speed-time 25)

# Use only this repository's short-lived job credential. curl strips the
# Authorization header when GitCode redirects to its file CDN.
release=
if [[ -n $job_token && ${ATOMGIT_REPOSITORY:-} =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]]; then
    release="https://api.gitcode.com/api/v5/repos/$ATOMGIT_REPOSITORY/releases/ci-tools-${pin:0:12}/attach_files"
fi

from_release() {
    local name=$1 dest=$2
    [[ -n $release ]] || return 1
    echo "Reading $name from the project Release"
    printf 'Authorization: Bearer %s\n' "$job_token" |
        curl -q "${curl_opts[@]}" --max-time 150 --header @- "$release/$name/download" -o "$dest" \
            -w 'Cache download HTTP %{http_code} after %{num_redirects} redirects\n'
}

cache="$tmp/$asset"
if [[ -n ${GITFAB_TOOLS_ARCHIVE:-} ]]; then
    cp "$GITFAB_TOOLS_ARCHIVE" "$cache"
elif ! from_release "$asset" "$cache"; then
    rm -f -- "$cache"
    echo 'Tool cache unavailable. Building from the pinned sources.'
fi

# Each file is checked against the Rust distribution manifest, including
# when the network requires a mirror. No bootstrap script from the network.
get_part() {
    local sha=$1 path=$2 dest="$tmp/${2##*/}" base
    if [[ -n ${GITFAB_RUST_ARCHIVES:-} ]]; then
        cp "$GITFAB_RUST_ARCHIVES/${path##*/}" "$dest"
    elif ! from_release "${path##*/}" "$dest"; then
        rm -f -- "$dest"
        for base in https://rsproxy.cn https://static.rust-lang.org; do
            echo "Fetching $path from $base"
            if curl -q "${curl_opts[@]}" --max-time 180 "$base/dist/$path" -o "$dest"; then
                break
            fi
            rm -f -- "$dest"
        done
    fi
    printf '%s  %s\n' "$sha" "$dest" | sha256sum -c -
}

install_rust() {
    local v=$1 prefix="$root/target/rust-$1" sha path item pid
    local -a files=() pids=()
    while read -r sha path; do
        [[ $path == *-"$v"-x86_64-unknown-linux-gnu.tar.xz ]] || continue
        files+=("${path##*/}")
        get_part "$sha" "$path" &
        pids+=("$!")
    done <.gitcode/rust-linux.sha256
    test "${#files[@]}" -eq 3
    local failed=0
    for pid in "${pids[@]}"; do wait "$pid" || failed=1; done
    test "$failed" -eq 0
    for item in "${files[@]}"; do
        tar -xJf "$tmp/$item" -C "$tmp"
        "$tmp/${item%.tar.xz}/install.sh" --prefix="$prefix" --disable-ldconfig
    done
    "$prefix/bin/rustc" -V | grep -F "rustc $v "
    "$prefix/bin/cargo" -V | grep -F "cargo $v "
}

if [[ -f $cache ]]; then
    printf '%s  %s\n' "$pin" "$cache" | sha256sum -c -
fi
install_rust 1.100.0
unset job_token
release=

if [[ -f $cache ]]; then
    mkdir target/tool-cache
    tar -xmJf "$cache" --no-same-owner -C target/tool-cache
    (cd target/tool-cache && sha256sum -c build.sha256)
    sha256sum -c target/tool-cache/demos.sha256
    test -x target/tool-cache/bin/agent-spec
    test -x target/tool-cache/bin/ael
    ln -s tool-cache/bin target/assurance-bin
    mkdir -p target/assurance-cargo
    cat >target/assurance-cargo/config.toml <<'CONFIG'
[net]
offline = true
[source.crates-io]
replace-with = "vendored"
[source.vendored]
directory = "tool-cache/vendor"
CONFIG
else
    install_rust 1.100.1
    PATH="$root/target/rust-1.100.1/bin:$PATH" timeout 1800 bash scripts/build_assurance_tools.sh target/assurance-bin
fi
target/assurance-bin/agent-spec --version
target/assurance-bin/ael assurance --evidence-schema >/dev/null
