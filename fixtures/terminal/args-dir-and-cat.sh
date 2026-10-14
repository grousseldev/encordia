#!/bin/sh
# Fake Source: prints each argument on its own line, then its directory,
# then echoes input.
for arg in "$@"; do echo "arg:$arg"; done
echo "dir:$(pwd)"
exec cat
