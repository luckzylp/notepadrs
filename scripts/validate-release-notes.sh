#!/usr/bin/env bash
# Validate the mandatory categorized GitHub release-notes format.
set -euo pipefail

file="${1:?usage: $0 <release-notes-file>}"

if [ ! -s "$file" ]; then
  echo "error: release notes file is missing or empty: $file" >&2
  echo "See docs/RELEASE_POLICY.md and .github/release-notes/TEMPLATE.md." >&2
  exit 1
fi

content="$(tr -d '\r' < "$file")"
first_line="${content%%$'\n'*}"
if ! grep -Eq '^# NotepadRS v[0-9]+\.[0-9]+\.[0-9]+$' <<< "$first_line"; then
  echo "error: $file must start with a heading like '# NotepadRS vX.Y.Z'" >&2
  exit 1
fi

headings="$(printf '%s\n' "$content" | grep -E '^## ' || true)"
expected="$(printf '%s\n' '## Features' '## Bug Fixes' '## Breaking Changes and Notices')"
if [ "$headings" != "$expected" ]; then
  echo "error: $file must contain exactly these ## sections in order: Features, Bug Fixes, Breaking Changes and Notices" >&2
  exit 1
fi

if printf '%s\n' "$content" | grep -Fiq 'Full Changelog'; then
  echo "error: $file contains a banned auto-generated comparison footer" >&2
  exit 1
fi

echo "Validated categorized release notes: $file"
