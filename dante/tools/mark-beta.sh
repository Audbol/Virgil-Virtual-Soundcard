#!/bin/sh
# Marks tester builds: puts "dante-beta.<commit>" after the version in the
# name of every file in DIR (Virgil-0.8.8-win64-setup.exe becomes
# Virgil-0.8.8-dante-beta.1a2b3c4-win64-setup.exe), so they are not taken
# for Virgil's releases. Used by .github/workflows/tester-build.yml.
#   tools/mark-beta.sh DIR
set -eu
dir=${1:?usage: mark-beta.sh DIR}
[ -d "$dir" ] && [ "$(cd "$dir" && pwd)" != / ] || { echo "mark-beta.sh: $dir is not a dist folder" >&2; exit 1; }
commit=$(git -C "$(dirname "$0")/.." rev-parse --short=7 HEAD)
for f in "$dir"/*; do
	[ -f "$f" ] || continue
	name=$(basename "$f")
	new=$(printf '%s' "$name" | sed -E "s/([0-9]+\.[0-9]+\.[0-9]+)/\1-dante-beta.$commit/")
	[ "$new" = "$name" ] && new="dante-beta.$commit-$name"
	mv "$f" "$dir/$new"
done
ls -l "$dir"
