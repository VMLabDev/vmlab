#!/usr/bin/env bash
# List untracked build inputs for release-local and release-doctor.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# The container builds from the whole checkout, so a file that HEAD does not
# hold changes the assets too: an untracked .cargo/config.toml sets rustflags,
# [env], [patch] or a source replacement. Only the tracked .gitignore files
# count as excludes: they are part of HEAD. .git/info/exclude and the user's
# core.excludesFile are not read here. An untracked .gitignore is read by this
# listing, and one that ignores itself (`*`) hides its whole directory, so the
# loop below refuses every untracked .gitignore that a tracked one does not
# ignore.
untracked="$(git ls-files --others --directory --no-empty-directory --exclude-per-directory=.gitignore)"
while IFS= read -r -d '' ignore_file; do
  # The rule that ignores the file, with the file that holds the rule. Git
  # stops at the first ignored parent directory, so a file under target/ names
  # the tracked .gitignore of the root, whatever the file itself says.
  source=""
  IFS= read -r -d '' source < <(printf '%s\0' "$ignore_file" | git check-ignore -v -z --stdin || true) || true
  if [ -n "$source" ] && git ls-files --error-unmatch -- "$source" >/dev/null 2>&1; then
    continue
  fi
  case $'\n'"$untracked"$'\n' in
    *$'\n'"$ignore_file"$'\n'*) ;;
    *) untracked="${untracked:+$untracked$'\n'}$ignore_file" ;;
  esac
done < <(git ls-files --others -z -- ':(glob)**/.gitignore')
printf '%s\n' "$untracked"
