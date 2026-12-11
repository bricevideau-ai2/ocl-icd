#!/bin/sh
# Print the path of the shared library described by a libtool .la file.
# Usage: lib-path.sh /path/to/libfoo.la
set -eu
if [ $# -ne 1 ]; then
  echo "usage: $0 /path/to/libfoo.la" >&2
  exit 2
fi
la=$1
if [ ! -f "$la" ]; then
  echo "libtool archive not found: $la" >&2
  exit 1
fi
dir=$(CDPATH= cd -- "$(dirname -- "$la")" && pwd)

# dlname is libtool's canonical shared-object name.  It is the right name
# on Linux (.so), macOS (.dylib for libraries, .so for modules), and other
# libtool targets.
dlname=$(sed -n "s/^dlname='\\(.*\\)'$/\\1/p" "$la")
if [ -n "$dlname" ] && [ -f "$dir/.libs/$dlname" ]; then
  printf '%s\n' "$dir/.libs/$dlname"
  exit 0
fi

# Fall back to the first existing name in library_names.
names=$(sed -n "s/^library_names='\\(.*\\)'$/\\1/p" "$la")
for name in $names; do
  if [ -f "$dir/.libs/$name" ]; then
    printf '%s\n' "$dir/.libs/$name"
    exit 0
  fi
done

echo "no shared library found for $la (dlname='$dlname')" >&2
exit 1
