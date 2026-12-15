#!/bin/sh
# Offline only. Compare the archive SHA-256 and key fingerprints through a separate channel first.
set -eu
umask 077
cd "$(dirname "$0")"
unset PYTHONPATH PYTHONHOME
exec python3 -B -I source/delivery/verify.py "$@"
