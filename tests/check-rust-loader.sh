#!/bin/sh
# Fail unless the given libOpenCL contains the Rust loader marker.
if [ $# -ne 1 ]; then
  echo "usage: $0 /path/to/libOpenCL.so" >&2
  exit 2
fi
if strings "$1" 2>/dev/null | grep -q 'OCL-ICD-RUST-LOADER-MARKER-v1'; then
  exit 0
fi
echo "Rust loader marker not found in $1" >&2
exit 1
