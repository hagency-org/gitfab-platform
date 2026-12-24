#!/bin/sh
# Build the workshop binaries only. This is not a test of the customer's runner or Docker service.
set -eu
umask 077
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
# Only include the inputs required by the checklist, increments and browser verifier.
# Both acceptance/ and tests/ may contain private data from other runs.
set -- acceptance/worksheet.json acceptance/increments/http.inc tests/workshop.rs tests/ledger-reimport.cjs
set -- "$@" acceptance/lib/blackbox.py acceptance/lib/container_check.py
for id in 01 02 03 04 05; do
    set -- "$@" "acceptance/increments/DEMO-$id.md" "acceptance/increments/DEMO-$id.inc"
done
for dir in acceptance acceptance/increments acceptance/lib tests; do
    if [ -L "$dir" ]; then
        echo "Refusing linked directory $dir" >&2
        exit 1
    fi
done
for input do
    if [ ! -f "$input" ] || [ -L "$input" ]; then
        echo "Missing or linked build input $input" >&2
        exit 1
    fi
done
mkdir -p "$root/var"
output="$root/dist/linux-amd64/bin"
mkdir -p "$output"
rust='rust:1.99.0-bookworm@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6'
# Cargo verifies the vendored checksums against the frozen lock again inside the offline builder.
cargo vendor --locked --versioned-dirs var/vendor-linux >var/vendor-local.toml
export COPYFILE_DISABLE=1
tar -c -f - Cargo.toml Cargo.lock crates src ui "$@" var/vendor-linux var/vendor-local.toml |
docker run --rm -i --platform linux/amd64 --network none --cpus=3 --memory=2200m \
    --mount "type=bind,src=$output,dst=/out" \
    --mount type=volume,src=gitfab-workshop-rust-linux-amd64-v1,dst=/cargo-target \
    -e CARGO_TARGET_DIR=/cargo-target -e CARGO_PROFILE_RELEASE_STRIP=symbols -e CARGO_BUILD_JOBS=2 \
    -e OUTPUT_UID="$(id -u)" -e OUTPUT_GID="$(id -g)" \
    "$rust" sh -euc '
        mkdir /build && cd /build
        tar xf -
        find var/vendor-linux -type f -exec touch -t 200001010000 {} +
        # A tar input may be older than the compiled cache even if the contents differ.
        # Reuse dependency artifacts only. Never ship a stale workspace executable.
        cargo --config var/vendor-local.toml clean --release --frozen \
            -p gitfab-platform -p gitfab-events -p gitfab-runner -p gitfab-forge
        cargo --config var/vendor-local.toml build --release --frozen --workspace
        /cargo-target/release/gitfab check-manifest --help | grep -q -- "--keys"
        /cargo-target/release/gitfab manifest --help | grep -q -- "--workshop-key"
        /cargo-target/release/gitfab-platform check --help | grep -q -- "--anchors"
        /cargo-target/release/gitfab-platform browser-check --help | grep -q -- "--dry-run"
        /cargo-target/release/gitfab-platform field-check --help | grep -q -- "--execute"
        for bin in gitfab gitfab-platform gitfab-forge gitfab-runner; do
            /cargo-target/release/$bin --help >/dev/null
            install -m 755 -o "$OUTPUT_UID" -g "$OUTPUT_GID" "/cargo-target/release/$bin" "/out/$bin"
        done
    '
