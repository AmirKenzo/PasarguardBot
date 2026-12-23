#!/usr/bin/env bash
set -euo pipefail

awk -F'"' '/^\[/ { section = $0 } section == "[workspace.package]" && /^version *=/ { print $2 }' \
    "$(dirname "${BASH_SOURCE[0]}")/../Cargo.toml"
