#!/bin/sh
# Fake Source: reports its terminal type and directory, then echoes input.
echo "TERM=$TERM PWD=$(pwd)"
exec cat
