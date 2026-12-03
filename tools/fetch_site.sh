#!/bin/sh
# The published site (the branch gh-pages of this repository) in the
# directory $1, as a worktree; empty if there is none yet (see
# tools/push_site.sh).
set -e
if git fetch --quiet --depth=1 origin gh-pages; then
    git worktree add --quiet --detach "$1" FETCH_HEAD
else
    mkdir "$1"
fi
