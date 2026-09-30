#!/bin/sh
# Fake Source: prints its process id and its tty device, then echoes input.
echo "pid:$$"
echo "tty:$(tty)"
exec cat
