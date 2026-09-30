#!/bin/sh
# Fake Source: switches its terminal to raw mode, says so, then never
# reads its input (like a busy or suspended Source).
stty raw -echo
echo raw-ready
exec sleep 30
