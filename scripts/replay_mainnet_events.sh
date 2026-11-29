#!/usr/bin/env bash
# Tops up the cached mainnet event log and replays it with the current water_neuron code.
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
cache="$root/water_neuron/test_resources/mainnet_events"

cargo run --quiet --release --manifest-path "$root/scripts/mainnet_events/Cargo.toml" -- "$cache"
cargo test --manifest-path "$root/Cargo.toml" -p water_neuron --lib should_replay_mainnet_events \
    -- --ignored --nocapture
