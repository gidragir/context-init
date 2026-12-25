#!/bin/sh
# run.sh <event> <claude|agy>: calls `context-init hook`, passing stdin through.
# A plugin must never block the agent, so every failure ends in silence with 0.
# Antigravity wants a decision from every PreToolUse hook, so there silence is
# "allow". That grants nothing only because hooks.json sends it file reads alone.

# The first release that knows the events below.
MIN_VERSION="0.10.0"

event=$1
harness=$2
project=${CLAUDE_PROJECT_DIR:-$PWD}

quiet() {
    if [ "$event $harness" = "guard agy" ]; then
        printf '%s\n' '{"decision":"allow"}'
    fi
    exit 0
}

# Problems with the binary are told once, at session start, and only where
# context-init is in use.
notice() {
    if [ "$event" = session-start ] && [ -d "$project/.context-init/knowledge" ]; then
        printf '%s\n' "$1"
    fi
    quiet
}

command -v context-init >/dev/null 2>&1 ||
    notice "context-init is not installed. Install it: cargo binstall context-init"

# Printed only after a clean exit: a half-written answer must not reach the agent.
out=$(context-init hook "$event" --harness "$harness" 2>/dev/null)
case $? in
0)
    if [ "$event" != session-start ] && [ -n "$out" ]; then
        printf '%s\n' "$out"
        exit 0
    fi
    ;;
2) notice "context-init is too old for this plugin. Update to >= $MIN_VERSION: cargo binstall context-init" ;;
esac
quiet
