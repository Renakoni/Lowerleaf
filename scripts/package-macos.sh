#!/bin/bash
set -eu
export PATH="$PATH:$HOME/.cargo/bin"
exec python3 "$(dirname "$0")/package-macos.py" "$@"
