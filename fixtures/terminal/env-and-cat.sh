#!/bin/sh
# Fake Source: reports its terminal type, image protocol and directory,
# then echoes input.
echo "TERM=$TERM PI_FORCE_IMAGE_PROTOCOL=$PI_FORCE_IMAGE_PROTOCOL PWD=$(pwd)"
exec cat
