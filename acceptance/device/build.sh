#!/usr/bin/env bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
mkdir -p target
work=$(mktemp -d "$PWD/target/device-build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
case "$(uname -s)/${1:-}" in
    Darwin/apple)
        xcrun clang++ -std=c++17 -Wall -O2 -fobjc-arc -framework Foundation -framework Metal \
            apple.mm -o "$work/program" ;;
    Linux/nvidia)
        nvcc -std=c++17 -O2 -arch=native discrete.cu -o "$work/program" ;;
    Linux/amd)
        hipcc -std=c++17 -O2 -x hip discrete.cu -o "$work/program" ;;
    *)
        echo 'usage: bash build.sh apple|nvidia|amd' >&2
        exit 2 ;;
esac
GITFAB_DEVICE="$1" "$work/program" --test
mv "$work/program" target/program
printf '%s\n' "$1" >target/device
