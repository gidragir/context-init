#!/bin/sh
# Probe hook: save the payload of every call; refuse reads that mention PROBE_DENY.
dir="${TMPDIR:-/tmp}/context-init-probe"
mkdir -p "$dir" || exit 0
base="$dir/$(date +%s%N)-$$"
cat > "$base.json"
printf '%s %s\n' "${1:-unknown}" "$PWD" > "$base.cwd"
if grep -q PROBE_DENY "$base.json"; then
    case "$1" in
    claude) printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"probe reason 7391"}}' ;;
    agy) printf '%s\n' '{"decision":"deny","reason":"probe reason 7391"}' ;;
    esac
fi
exit 0
