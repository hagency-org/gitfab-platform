#!/bin/bash
# Run in the final image, including when it is read-only and has no network.
set -euo pipefail
export LC_ALL=C AEL_NO_DAEMON=1

fail() { printf 'Project runner: %s\n' "$1" >&2; exit 1; }
platform=$(uname -sm)
[[ $platform == 'Linux x86_64' ]] || fail "expected Linux x86_64, found $platform"
libc=$(getconf GNU_LIBC_VERSION)
[[ $libc =~ ^glibc[[:space:]]([0-9]+)\.([0-9]+)$ ]] || fail "unsupported libc: $libc"
major=${BASH_REMATCH[1]}
minor=${BASH_REMATCH[2]}
(( major > 2 || (major == 2 && minor >= 39) )) || fail "need glibc >= 2.39, found $libc"

rust=$(rustc --version)
[[ $rust == 'rustc 1.100.0 '* ]] || fail "unexpected Rust version: $rust"
spec=$(agent-spec --version)
[[ $spec == 'agent-spec 2.0.0' ]] || fail "unexpected agent-spec version: $spec"

# Hash the actual schema from AEL 9c3dc69c, including its trailing newline.
# A successful --version for agent-spec cannot establish that AEL also loads.
schema=$(ael assurance --evidence-schema | sha256sum)
expected=0b25dd929a5e298853b0a52ba1aa69dfd5408e872cf903596cf704cb76b5ed8b
[[ $schema == "$expected  -" ]] || fail "unexpected AEL evidence schema"
printf '%s | %s | %s | %s | AEL schema %s\n' "$platform" "$libc" "$rust" "$spec" "$expected"
