#!/bin/bash

# Set "chatgpt.cliExecutable": "/Users/<USERNAME>/code/xkodr/scripts/debug-xkodr.sh" in VSCode settings to always get the
# latest xkodr-rs binary when debugging Xkodr Extension.


set -euo pipefail

XKODR_RS_DIR=$(realpath "$(dirname "$0")/../xkodr-rs")
(cd "$XKODR_RS_DIR" && cargo run --quiet --bin xkodr -- "$@")
