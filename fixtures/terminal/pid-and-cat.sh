#!/bin/sh
# Fake Source: prints its process id, then echoes input.
echo "pid:$$"
exec cat
