#!/bin/bash
set -e
cd "$(git rev-parse --show-toplevel)"
cargo run --release -p tc -- --exe ../../bench/bench.exe --out out/benchfnt --scan-memory --functions --abi-trust
