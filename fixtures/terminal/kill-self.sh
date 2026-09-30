#!/bin/sh
# Fake Source killed by a signal: prints a last line, then SIGKILLs itself.
echo dying
kill -KILL $$
