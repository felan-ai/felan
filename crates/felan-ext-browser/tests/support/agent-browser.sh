#!/bin/sh
set -eu
printf '%s\0' "$@" > arguments
/bin/cat stdout
/bin/cat stderr >&2
exit "$(/bin/cat code)"
