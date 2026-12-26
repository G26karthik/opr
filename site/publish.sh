#!/bin/sh
# Builds the website and makes it the only commit of the branch gh-pages: sh site/publish.sh [--dry-run]
# sh site/publish.sh --draft 2026-12-28 builds it for the draft that comes out on that day, into gh-pages-next: publish.yml puts it online.
# The commit is made in this repository, so it carries this repository's identity. A new one (git init) takes the
# computer's, and once published a private address that way.
set -eu
cd "$(dirname "$0")/.."
case "$(git var GIT_AUTHOR_IDENT) $(git var GIT_COMMITTER_IDENT)" in
  *@users.noreply.github.com*@users.noreply.github.com*) ;;
  *) echo "user.email of this repository is not GitHub's no-reply address" >&2; exit 1 ;;
esac
branch=gh-pages
if [ "${1-}" = --draft ]; then
  branch=gh-pages-next
  python site/build.py --out _site --draft "$2"
  shift 2
else
  python site/build.py --out _site
fi
git=$(git rev-parse --absolute-git-dir)
export GIT_INDEX_FILE="$git/pages-index"
rm -f "$GIT_INDEX_FILE"
(cd _site && git --git-dir="$git" --work-tree=. add -A -f .)
commit=$(git commit-tree "$(git write-tree)" -m "Website")
rm -f "$GIT_INDEX_FILE"
git push -f "$@" https://github.com/G26karthik/opr "$commit:refs/heads/$branch"
