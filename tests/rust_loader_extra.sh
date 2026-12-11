#!/bin/sh
# Extra tests for the Rust loader.  $1 is the top build directory.
set -eu
top="$1"
script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
OCL_ICD_UNLOAD_ORDER_LOG="$top/tests/unload-order.log"
rm -f "$OCL_ICD_UNLOAD_ORDER_LOG" "$top/tests/unload-order.out"

# The loader under test must be the Rust one.
"$script_dir/check-rust-loader.sh" "$top/.libs/libOpenCL.so"

# Load A then B.  B has more GPUs, so platform sorting must list B first.
OCL_ICD_FILENAMES="$top/.libs/libunloadorderA.so:$top/.libs/libunloadorderB.so" \
OCL_ICD_VENDORS=/nonexistent \
OCL_ICD_PLATFORM_SORT=devices \
  "$top/ocl_test" > "$top/tests/unload-order.out" 2>/dev/null

second_line=$(sed -n '2p' "$top/tests/unload-order.out")
third_line=$(sed -n '3p' "$top/tests/unload-order.out")
[ "$second_line" = "unload order B" ] || {
  echo "platform sorting failed: expected 'unload order B', got '$second_line'" >&2
  exit 1
}
[ "$third_line" = "unload order A" ] || {
  echo "platform sorting failed: expected 'unload order A', got '$third_line'" >&2
  exit 1
}

# Deinitialize while the process is still running (cllayerinfo does this),
# so that the log records dlclose order rather than process-exit order.
OCL_ICD_FILENAMES="$top/.libs/libunloadorderA.so:$top/.libs/libunloadorderB.so" \
OCL_ICD_VENDORS=/nonexistent \
OCL_ICD_PLATFORM_SORT=devices \
OCL_ICD_UNLOAD_ORDER_LOG="$OCL_ICD_UNLOAD_ORDER_LOG" \
  "$top/cllayerinfo" > /dev/null 2>&1

expected="load A
load B
unload B
unload A"
actual=$(cat "$OCL_ICD_UNLOAD_ORDER_LOG")
[ "$actual" = "$expected" ] || {
  echo "unload order mismatch" >&2
  echo "expected:" >&2
  echo "$expected" >&2
  echo "actual:" >&2
  echo "$actual" >&2
  exit 1
}

echo "rust loader extra tests: OK"
