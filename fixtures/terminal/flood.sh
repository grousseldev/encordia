#!/bin/sh
# Fake Source: writes about 16 MB in one go, then a last marker line and
# exits.
yes 0123456789012345678901234567890123456789 | head -c 16000000
echo
echo END-OF-FLOOD
