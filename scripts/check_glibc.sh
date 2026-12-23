#!/usr/bin/env bash
# Fails if a program needs a newer glibc than the given one.
#
# Usage: scripts/check_glibc.sh <program> <newest allowed glibc>
set -euo pipefail

program="$1"
max="$2"
glibc="$(readelf -V "$program" | grep -oE 'GLIBC_[0-9.]+' | sed 's/GLIBC_//' | sort -Vu | tail -n 1 || true)"
if [ -z "$glibc" ]; then
    echo "ERROR: could not read the glibc version of $program" >&2
    exit 1
fi
if [ "$(printf '%s\n' "$glibc" "$max" | sort -V | tail -n 1)" != "$max" ]; then
    echo "ERROR: $program needs glibc $glibc, newer than $max, because of:" >&2
    readelf -W --dyn-syms "$program" | grep "GLIBC_$glibc" >&2 || true
    exit 1
fi
echo "$program: glibc $glibc"
