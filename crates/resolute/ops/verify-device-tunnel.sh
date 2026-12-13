#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:?Set a private build directory}" RESOLUTE_REQUIRE_SANDBOX=1 cargo test --test device_contract_gate -- --nocapture < /dev/null
