#!/bin/sh
# Fake Source: prints its terminal size once a line is typed, then echoes input.
read _
stty size
exec cat
