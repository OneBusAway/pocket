#!/bin/sh
# Checks OneBusAway Pocket's arrivals against a OneBusAway server's for every
# agency in parity/ (one pocket.toml each, with a [parity] section naming
# the server's agency). Fails if any agency fails, after trying them all.
#
#   scripts/parity.sh frozen   Compare what was recorded in parity/frozen/:
#                              no network, the same answer every time. An
#                              agency with nothing recorded is skipped.
#   scripts/parity.sh live     Ask the feeds and the server as they are now,
#                              one agency after another so the server isn't
#                              asked much at once.
#   scripts/parity.sh record   A live check that also records what it
#                              compared, replacing an agency's frozen check
#                              only if the two sides agreed about every
#                              arrival.
#
# Run them with `mise run parity`, `parity-live` and `parity-record`; further
# arguments go to `oba-pocket parity` (e.g. `--min-compared 10`).
# $OBA_API_KEY is the server's key, if you have one. In GitHub Actions each
# agency's report also goes to the job summary.
set -u

mode=${1:-frozen}
[ $# -gt 0 ] && shift
case $mode in
frozen | live | record) ;;
*)
    echo "usage: $0 [frozen|live|record] [arguments for oba-pocket parity]" >&2
    exit 2
    ;;
esac

cd "$(dirname "$0")/.." || exit 1
cargo build --release --locked -p oba-pocket || exit 1

report=$(mktemp)
recording=$(mktemp -d)
trap 'rm -rf "$report" "$recording"' EXIT
failed=""
passed=""
for config in parity/*.toml; do
    name=$(basename "$config" .toml)
    frozen=parity/frozen/$name
    echo "== $name"
    check() {
        target/release/oba-pocket --config "$config" --cache-dir target/parity-cache parity "$@" >"$report" 2>&1
    }
    case $mode in
    frozen)
        if [ ! -d "$frozen" ]; then
            echo "Nothing recorded: skipped."
            continue
        fi
        # Nothing here changes but our own code, and the two sides agreed
        # when it was recorded: any difference now is ours. A recording
        # that compares nothing checks nothing.
        check --frozen "$frozen" --max-mismatch-percent 0 --min-compared 1 "$@"
        ;;
    live | record)
        # The server limits how often it's asked, most of all with the
        # shared TEST key: let it forget the last agency's questions.
        [ -z "$failed$passed" ] || sleep 10
        if [ "$mode" = live ]; then
            check "$@"
        else
            # Recorded aside, and kept only if the two sides agree about
            # every arrival: a frozen check starts out with no differences,
            # so that any it shows later are ours. Try again in a minute if
            # a bus was reported between the two answers.
            rm -rf "${recording:?}/$name"
            check --record "$recording/$name" --max-mismatch-percent 0 --min-compared 1 "$@" &&
                rm -rf "$frozen" && mkdir -p parity/frozen && mv "$recording/$name" "$frozen"
        fi
        ;;
    esac
    if [ $? -eq 0 ]; then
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
if [ -z "$passed" ]; then
    echo "Nothing was compared." >&2
    exit 1
fi
