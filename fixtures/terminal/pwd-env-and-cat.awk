#!/usr/bin/awk -f
# Fake Source: reports the PWD environment variable it inherited, as it is.
# (awk, not sh: a shell resets a stale PWD to its real directory at start,
# which OpenCode does not.) Then keeps reading input until closed.
BEGIN {
    print "PWD_ENV=" ENVIRON["PWD"]
    while ((getline line) > 0) print line
}
