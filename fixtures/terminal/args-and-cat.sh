#!/bin/sh
# Fake Source: prints each argument on its own line, then echoes input.
for arg in "$@"; do echo "arg:$arg"; done
exec cat
