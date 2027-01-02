#!/usr/bin/env python3
"""Builds the website into _site: python site/build.py [--out _site] [--draft 2026-12-28]. Standard library only.

pages/*.html are the pages: a few "key: value" lines, an empty line, then the content. {{name}} is replaced.
The version and the sizes of the downloads come from the latest published release on GitHub, so a build is never ahead of it.
With --draft and the day it comes out, they come from the draft of DESCRIBES, for publish.yml to put online with it.
A domain of its own on GitHub Pages: put it into DOMAIN and point its DNS there. Another host (docs/dev/AMPLIFY.md): set SITE_BASE.
Everything a build needs is in this folder, the films too. Without a network it takes the release from release.json.
"""
import argparse, datetime, html, json, os, re, shutil, subprocess, urllib.parse, urllib.request
from pathlib import Path

DOMAIN = ""  # for example "opr.example"
REPO = "G26karthik/opr"
AMPLIFY, BRANCH = os.environ.get("AWS_APP_ID"), os.environ.get("AWS_BRANCH", "")
# The address the pages name as their own (canonical, previews of a link, sitemap).
BASE = (os.environ.get("SITE_BASE") or (f"https://{DOMAIN}" if DOMAIN else f"https://{BRANCH}.{AMPLIFY}.amplifyapp.com" if AMPLIFY else "https://g26karthik.github.io/opr")).rstrip("/") + "/"
PREVIEW = bool(AMPLIFY) and (BRANCH != "main" or bool(os.environ.get("AWS_PULL_REQUEST_ID")))  # kept out of search engines
LOGS = {
    False: 'GitHub, which <a href="https://docs.github.com/en/pages/getting-started-with-github-pages/what-is-github-pages">logs visitors\' IP addresses</a> for security',
    True: 'Amazon Web Services, whose <a href="https://docs.aws.amazon.com/amplify/hosting/userguide/access-logs.html">access logs</a> hold visitors\' IP addresses and can be read by us',
}
HERE = Path(__file__).parent
DESCRIBES = "1.2.1"  # the version whose features the pages describe


def release(day):
    if day:
        said = subprocess.run(["gh", "release", "view", f"v{DESCRIBES}", "--repo", REPO, "--json", "tagName,assets"], check=True, capture_output=True, text=True).stdout
        data = json.loads(said) | {"tag_name": f"v{DESCRIBES}", "published_at": day}
    else:
        try:
            with urllib.request.urlopen(f"https://api.github.com/repos/{REPO}/releases/latest", timeout=20) as r:
                data = json.load(r)
        except OSError as e:
            if AMPLIFY:
                raise  # a failed deployment keeps the last good one; an old snapshot would replace it
            print(f"GitHub not reached ({e}): using site/release.json, which may be behind")
            return json.loads((HERE / "release.json").read_text(encoding="utf-8"))
    files = f"https://github.com/{REPO}/releases/download/{data['tag_name']}/"  # a draft names other addresses until it is published
    return {"version": data["tag_name"].lstrip("v"), "date": data["published_at"][:10], "assets": {a["name"]: [files + a["name"], a["size"]] for a in data["assets"]}}


def values(rel):
    older = tuple(map(int, rel["version"].split("."))) < tuple(map(int, DESCRIBES.split(".")))
    code = f"https://github.com/{REPO}/blob/main"
    v = {"version": rel["version"], "date": rel["date"], "repo": f"https://github.com/{REPO}", "code": code, "docs": code + "/docs", "base": BASE}
    for key, end in {"win": "windows-x64.zip", "winarm": "windows-arm64.zip", "mac": "macos-arm64.dmg", "macintel": "macos-x64.dmg", "appimage": "linux-x86_64.AppImage",
                     "appimagearm": "linux-aarch64.AppImage", "tar": "linux-x86_64.tar.xz", "tararm": "linux-aarch64.tar.xz"}.items():
        url, size = next(a for n, a in rel["assets"].items() if n.endswith(end))
        v[key], v[key + "_mb"] = url, f"{size / 1e6:.1f}"
    v["max_mb"] = str(int(max(float(v[k]) for k in v if k.endswith("_mb"))) + 1)
    v["host"], v["robots"] = LOGS[bool(AMPLIFY)], '<meta name="robots" content="noindex">' if PREVIEW else ""
    # The day of the release as the changelog gives it; GitHub's is in UTC and may be the day before.
    log = HERE.parent / "CHANGELOG.md"  # not there when the folder is built on its own
    said = log.exists() and re.search(rf"^## {re.escape(rel['version'])} \((\d{{4}}-\d\d-\d\d)\)", log.read_text(encoding="utf-8"), re.M)
    day = datetime.date.fromisoformat(said[1] if said else rel["date"])
    v["released"] = f"{day.day} {day:%B %Y}"
    v["sums"] = f"https://github.com/{REPO}/releases/download/v{rel['version']}/SHA256SUMS"
    v["measured"] = fill((HERE / "measured.html").read_text(encoding="utf-8"), v)
    v["hour"] = "<i></i>" * 90  # 2,705 MB, one square for every 30, as in the film
    v["early"] = f'<p class="early">These pages describe OPR {DESCRIBES}, which isn\'t out yet. Today\'s download is {rel["version"]}.</p>' if older else ""
    return v


def fill(text, v):
    def one(m):
        if m[1] not in v:
            raise SystemExit(f"unknown name {{{{{m[1]}}}}}")
        return v[m[1]]
    return re.sub(r"\{\{(\w+)\}\}", one, text)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="_site")
    ap.add_argument("--draft", metavar="DAY")
    args = ap.parse_args()
    out = Path(args.out)
    shutil.rmtree(out, ignore_errors=True)
    shutil.copytree(HERE / "static", out)
    v, layout, urls = values(release(args.draft)), (HERE / "layout.html").read_text(encoding="utf-8"), []
    for page in sorted((HERE / "pages").glob("*.html")):
        head, body = page.read_text(encoding="utf-8").split("\n\n", 1)
        meta = dict(line.split(": ", 1) for line in head.splitlines())
        path = meta["path"].strip("/")
        up = "../" * (path.count("/") + 1) if path else "./"
        url = BASE + (path + "/" if path else "")
        extra = {"root": up, "url": url, "title": html.escape(fill(meta["title"], v)), "description": html.escape(fill(meta["description"], v), quote=True), "kind": meta.get("kind", "guide")}
        extra["data"] = fill((HERE / "data.json").read_text(encoding="utf-8"), v | extra) if not path else json.dumps(
            {"@context": "https://schema.org", "@type": "TechArticle", "headline": fill(meta["title"], v), "description": fill(meta["description"], v), "url": url, "image": BASE + "img/card.jpg"})
        target = out / path / "index.html"
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(fill(layout, v | extra | {"content": fill(body, v | extra)}), encoding="utf-8")
        urls.append(url)
    (out / "sitemap.xml").write_text('<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n' + "".join(f"<url><loc>{u}</loc><lastmod>{v['date']}</lastmod></url>\n" for u in urls) + "</urlset>\n", encoding="utf-8")
    (out / "robots.txt").write_text(f"User-agent: *\nAllow: /\nSitemap: {BASE}sitemap.xml\n", encoding="utf-8")
    (out / "llms.txt").write_text(fill((HERE / "llms.txt").read_text(encoding="utf-8"), v), encoding="utf-8")
    (out / "404.html").write_text(fill(layout, v | {"root": urllib.parse.urlsplit(BASE).path, "url": BASE, "title": "Not here - OPR", "description": "This page does not exist.", "kind": "guide", "data": "{}", "content": '<article class="text"><h1>Nothing in frame.</h1><p>There is no page at this address. It may have moved. <a href="' + BASE + '">Go to the start</a>.</p></article>'}), encoding="utf-8")
    (out / ".nojekyll").write_text("")
    if DOMAIN:
        (out / "CNAME").write_text(DOMAIN + "\n")
    missing = [f"{p.relative_to(out)}: {m}" for p in out.rglob("*.html") if p.name != "404.html" for m in re.findall(r'(?:href|src|poster)="(?!https?:|#|mailto:|data:)([^"#]+)', p.read_text(encoding="utf-8")) if not ((p.parent / m).exists())]
    if missing:
        raise SystemExit("broken links:\n" + "\n".join(missing))
    print(f"{len(urls)} pages for version {v['version']} in {out}")


if __name__ == "__main__":
    main()
