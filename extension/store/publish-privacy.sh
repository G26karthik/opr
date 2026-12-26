#!/bin/sh
# Adds the extension's privacy page to the live website and changes nothing else there: sh extension/store/publish-privacy.sh <folder with site/> [--rehearse]
# The folder is a checkout of the branch extension-privacy-page. Refuses until desktop release 1.2.0 and its website are out. The push is not forced:
# if the website changes meanwhile, it fails instead of overwriting.
set -eu
site=https://g26karthik.github.io/opr/ repo=G26karthik/opr
cd "$1"
if [ "${2-}" != --rehearse ]; then
  [ "$(gh release view v1.2.0 --repo $repo --json isDraft --jq .isDraft)" = false ] || { echo "1.2.0 is not published yet: nothing done"; exit 1; }
  [ -z "$(git ls-remote origin refs/heads/gh-pages-next)" ] || { echo "the release's website is still waiting to go online: nothing done"; exit 1; }
  curl -fsS "$site" | grep -q download/v1.2.0/ || { echo "the website does not show 1.2.0 yet: nothing done"; exit 1; }
fi
case "$(git var GIT_COMMITTER_IDENT)" in *@users.noreply.github.com*) ;; *) echo "not GitHub's no-reply address: nothing done"; exit 1 ;; esac
python site/build.py --out _site
git fetch -q origin gh-pages
live=$(git rev-parse FETCH_HEAD)
GIT_INDEX_FILE=$(git rev-parse --absolute-git-dir)/privacy-index
export GIT_INDEX_FILE
git read-tree "$live"
git update-index --add --cacheinfo "100644,$(git hash-object -w --no-filters _site/extension/privacy/index.html),extension/privacy/index.html"
new=$(git commit-tree "$(git write-tree)" -p "$live" -m "Privacy page of the browser extension")
rm -f "$GIT_INDEX_FILE"
git diff --stat "$live" "$new"
if [ "${2-}" = --rehearse ]; then git push --dry-run origin "$new:refs/heads/gh-pages"; else git push origin "$new:refs/heads/gh-pages"; fi
