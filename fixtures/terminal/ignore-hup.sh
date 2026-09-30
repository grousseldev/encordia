#!/bin/sh
# Fake Source that ignores SIGHUP: only SIGKILL ends it.
trap '' HUP
echo "pid:$$"
while :; do sleep 0.2; done
