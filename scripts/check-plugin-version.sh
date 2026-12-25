#!/bin/sh
# check-plugin-version.sh <base-ref>: agents update a plugin by its version, so
# a change to the plugin's files has to raise it.
set -eu

base=$1
manifest=.claude-plugin/plugin.json

git cat-file -e "$base:$manifest" 2>/dev/null || exit 0

if git diff --quiet "$base...HEAD" -- .claude-plugin .antigravity-plugin hooks hooks.json mcp_config.json skills; then
    exit 0
fi

version() { git show "$1:$manifest" | sed -n 's/.*"version": *"\([^"]*\)".*/\1/p'; }
old=$(version "$base")
new=$(version HEAD)
newest=$(printf '%s\n%s\n' "$old" "$new" | sort -V | tail -n 1)
if [ "$new" = "$old" ] || [ "$newest" != "$new" ]; then
    echo "The plugin files changed: raise the version in the manifests above $old." >&2
    exit 1
fi
