#!/bin/sh
# Publish the directory $1 as the branch gh-pages of this repository: a
# single commit, force-pushed (see .github/workflows/bootstrap-status.yml).
set -e
cd "$1"
rm -rf .git
git init --quiet --initial-branch=gh-pages
git add --all
git -c user.name="github-actions[bot]" \
    -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
    commit --quiet --message "Bootstrap status"
git push --quiet --force \
    "https://x-access-token:${GITHUB_TOKEN}@github.com/${GITHUB_REPOSITORY}.git" \
    gh-pages
