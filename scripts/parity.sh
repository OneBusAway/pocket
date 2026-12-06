#!/bin/sh
# Checks OneBusAway Pocket's arrivals against a OneBusAway server's for every
# agency in parity/ (one pocket.toml each, with a [parity] section naming
# the server's agency), one after another so the server isn't asked much at
# once. Fails if any agency fails, after trying them all.
#
# Run it with `mise run parity`; arguments go to `oba-pocket parity` (e.g.
# `--min-compared 10`). $OBA_API_KEY is the server's key, if you have one.
# In GitHub Actions each agency's report also goes to the job summary.
set -u

cd "$(dirname "$0")/.." || exit 1
cargo build --release --locked -p oba-pocket || exit 1

report=$(mktemp)
trap 'rm -f "$report"' EXIT
failed=""
passed=""
for config in parity/*.toml; do
    name=$(basename "$config" .toml)
    # The server limits how often it's asked, most of all with the shared
    # TEST key: let it forget the last agency's questions.
    [ -z "$failed$passed" ] || sleep 10
    echo "== $name"
    if target/release/oba-pocket --config "$config" --cache-dir target/parity-cache parity "$@" >"$report" 2>&1; then
        outcome="agrees"
        passed="$passed $name"
    else
        outcome="FAILED"
        failed="$failed $name"
    fi
    cat "$report"
    if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
        {
            echo "### $name: $outcome"
            echo '```'
            cat "$report"
            echo '```'
        } >>"$GITHUB_STEP_SUMMARY"
    fi
done

if [ -n "$failed" ]; then
    echo "Parity failed for:$failed" >&2
    exit 1
fi
