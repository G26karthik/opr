#!/usr/bin/env python3
"""Checks what a change affects, before it is pushed. GitHub Actions runs the same checks from this file.

  python tools/check.py              the checks for what changed since the last push: seconds to some minutes, longest for the extension
  python tools/check.py --full       everything that can be known on this computer about the same change: before a release or a large merge
  python tools/check.py --all        not only for what changed (also with --full)
  python tools/check.py --list       what there is, and what would run now
  python tools/check.py --only NAME  single checks by name
  python tools/check.py --install    runs the quick checks before every push from this checkout
  python tools/check.py --release v1.2.0            is this commit ready for that tag? (ext-v2.0.0 for the browser extension)
  python tools/check.py --downloads DIR VERSION     are these exactly the files of a desktop release, with the right checksums?
  python tools/check.py --live       do the published release and the website give out what they promise?

Python 3.11 and nothing else to install for this file; a check that needs a tool says so. Outputs of the last run: target/check/*.log.
"""
import argparse, concurrent.futures, datetime, fnmatch, hashlib, importlib.util, io, json, os, platform, plistlib, re, shutil, stat, subprocess, sys, tarfile, tempfile, time, tomllib, zipfile
import urllib.parse, urllib.request, xml.etree.ElementTree
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS, CI = os.name == "nt", os.environ.get("GITHUB_ACTIONS") == "true"
REPO = "G26karthik/opr"
SITE = "https://g26karthik.github.io/opr/"
PROMISED = ["extension/privacy/"]  # addresses that others rely on, such as the stores: every build of the website has them
# Branch protection of main asks for these by name: a job that is renamed or never made would keep pull requests waiting for ever.
REQUIRED = ["fmt", "clippy and tests (windows-latest)", "clippy and tests (ubuntu-latest)", "clippy and tests (macos-latest)", "licences-and-advisories"]
DOWNLOADS = ["OPR-{v}-windows-x64.zip", "OPR-{v}-windows-arm64.zip", "OPR-{v}-macos-arm64.dmg", "OPR-{v}-macos-x64.dmg",
             "OPR-{v}-linux-x86_64.AppImage", "OPR-{v}-linux-aarch64.AppImage", "OPR-{v}-linux-x86_64.tar.xz", "OPR-{v}-linux-aarch64.tar.xz"]
ACTIONLINT = "1.7.12"
ACTIONLINT_SHA256 = {
    "windows_amd64.zip": "6e7241b51e6817ea6a047693d8e6fed13b31819c9a0dd6c5a726e1592d22f6e9", "windows_arm64.zip": "cadcf7ea4efe3a68728893813643cebe1185e5b1d4be5b96245f65c9a4d5ea41", "linux_amd64.tar.gz": "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8",
    "linux_arm64.tar.gz": "325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6", "darwin_amd64.tar.gz": "5b44c3bc2255115c9b69e30efc0fecdf498fdb63c5d58e17084fd5f16324c644", "darwin_arm64.tar.gz": "aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f",
}

# What a file belongs to. A file that nothing here knows counts for everything, so a new folder is checked too much rather than not at all.
AREAS = {
    "desktop": ["crates/app/*", "crates/engine/*", "vendor/*", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "rustfmt.toml", ".cargo/*"],
    "bench": ["crates/bench/*"],
    "licences": ["Cargo.toml", "Cargo.lock", "crates/*/Cargo.toml", "vendor/*", "deny.toml", "security-exceptions.toml", "packaging/about.toml", "packaging/third-party.hbs", "rust-toolchain.toml"],
    "extension": ["extension/*", ".github/workflows/extension*.yml"],
    "site": ["site/*"],
    "packaging": ["packaging/*", ".gitattributes", ".github/workflows/release.yml", "Cargo.toml", "CHANGELOG.md"],
    "workflows": [".github/*", ".githooks/*"],
    "docs": ["*.md", "docs/*", "LICENSE-*", ".gitignore"],
}
SHARED = ["tools/*", ".github/workflows/ci.yml", ".githooks/*"]  # decide how everything else is checked


class Failed(Exception):
    pass


def run(*command, cwd=ROOT, env=None):
    """Runs a command, returns what it printed, and fails with it."""
    tool = shutil.which(str(command[0]))
    if not tool:
        raise Failed(f"{command[0]} is not installed or not on the path. {TOOLS.get(command[0], '')}")
    r = subprocess.run([tool, *map(str, command[1:])], cwd=cwd, env=os.environ | (env or {}), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
    if r.returncode:
        raise Failed(f"$ {' '.join(map(str, command))}\n{r.stdout}\nended with {r.returncode}")
    return r.stdout


TOOLS = {"cargo": "https://rustup.rs", "node": "https://nodejs.org, version 22 or later", "sh": "It comes with Git for Windows.", "cargo-deny": "cargo install cargo-deny --locked", "ffmpeg": "https://ffmpeg.org"}


def unix(shell):
    """A Unix shell. On Windows the one of Git: the bash on the path there may be the one that starts a virtual Linux."""
    if WINDOWS:
        return Path(git("--exec-path")).parents[2] / f"usr/bin/{shell}.exe"
    return shell if shutil.which(shell) else "sh"


def git(*args):
    return run("git", *args).strip()


def tracked(*patterns):
    names = git("ls-files", "--cached", "--others", "--exclude-standard").splitlines()
    return [n for n in names if any(fnmatch.fnmatch(n, p) for p in patterns) and (ROOT / n).is_file()]


def read(name):
    return (ROOT / name).read_text(encoding="utf-8")


def insist(problems):
    if problems:
        raise Failed("\n".join(problems))


# ---- the checks ----

def desktop_format():
    return run("cargo", "fmt", "--all", "--", "--check")


def desktop_lint():
    return run("cargo", "clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings")


def desktop_tests():
    # Some tests open the default microphone, camera or screen. That is right on a hosted computer and wrong on somebody's own:
    # there the engine refuses them (platform/guard.rs), and the tests that need one are left out here.
    mine = [] if CI or os.environ.get("OPR_TEST_DEVICES") else ["--", "--skip", "platform::windows::audio", "--skip", "platform::windows::video::tests", "--skip", "platform::macos"]
    # The second run is the engine as the scripts drive the application: what that build must refuse.
    driven = ["cargo", "test", "--locked", "-p", "opr-engine", "--features", "test-devices", "--lib", "--", "platform::test_devices", "platform::guard", "the_driven_application"]
    own_screen = []
    if sys.platform == "linux":  # without -noreset the server starts over whenever its last client leaves, and refuses the next one meanwhile
        # The tests may look at the X server made for them, and are told which one that is.
        own_screen = ["xvfb-run", "-a", "-s", "-screen 0 1280x1024x24 -noreset", "sh", "-c", 'OPR_TEST_DISPLAY="$DISPLAY" exec "$@"', "sh"]
    return run(*own_screen, "cargo", "test", "--workspace", "--locked", *mine) + run(*own_screen, *driven)


def bench_compiles():
    # The scripts that drive the application refuse a build that could reach the user's screen or devices.
    return run(sys.executable, "crates/bench/scripts/test_refusals.py") + run("cargo", "check", "--locked", "--manifest-path", "crates/bench/Cargo.toml", env={"CARGO_TARGET_DIR": str(ROOT / "target/bench")})


def licences():
    run("cargo-deny", "--version")
    return run("cargo", "deny", "check")


def exception_problems(exceptions, ignored, locked, today, tag=None):
    """What is wrong with the accepted weaknesses. `ignored`: id -> last day in deny.toml; `locked`: name -> versions; `tag`: the desktop release that is asked for."""
    said = [f"{i} is in only one of deny.toml and security-exceptions.toml" for i in sorted(set(ignored) ^ {e.get("id") for e in exceptions})]
    for e in exceptions:
        empty = [k for k in ("id", "package", "version", "owner", "approved", "review_by", "releases", "fixed_in", "problem", "constraints", "exposure", "reason", "remedy") if not e.get(k)]
        if empty:
            said.append(f"{e.get('id')}: security-exceptions.toml does not say {', '.join(empty)}")
            continue
        name = f"{e['id']} ({e['package']} {e['version']})"
        if today > e["review_by"]:
            said.append(f"{name}: the exception ended on {e['review_by']}. Update the library, or ask the owner for a new decision")
        if locked.get(e["package"], set()) != {e["version"]}:
            said.append(f"{name}: Cargo.lock has {', '.join(sorted(locked.get(e['package'], []))) or 'no such library any more'}. The exception does not cover that: remove it, or ask the owner")
        if e["id"] in ignored and ignored[e["id"]] != str(e["review_by"]):
            said.append(f"{name}: deny.toml says expiry = {ignored[e['id']]}, security-exceptions.toml {e['review_by']}")
        if tag and tag not in e["releases"]:
            said.append(f"{name}: accepted for {', '.join(e['releases'])} only. {tag} would contain it too, so the owner has to decide again")
    return said


def exceptions(tag=None):
    accepted = tomllib.loads(read("security-exceptions.toml")).get("exception", [])
    ignored = {i.get("id", str(i)): i.get("expiry") for i in ({"id": x} if isinstance(x, str) else x for x in tomllib.loads(read("deny.toml"))["advisories"].get("ignore", []))}
    locked = {}
    for p in tomllib.loads(read("Cargo.lock"))["package"]:
        locked.setdefault(p["name"], set()).add(p["version"])
    insist(exception_problems(accepted, ignored, locked, datetime.datetime.now(datetime.timezone.utc).date(), tag))
    return "; ".join(f"{e['id']} accepted until {e['review_by']}" for e in accepted) or "none"


def fits(new, old):
    """Whether cargo takes `new` where `old` was asked for."""
    new, old = ([int(x) for x in re.split(r"[-+]", v)[0].split(".")] for v in (new, old))
    first = next((i for i, x in enumerate(old) if x), 2)
    return new > old and new[:first + 1] == old[:first + 1]


def ask(url, data=None):
    for wait in (2, 10, 0):
        try:
            headers = {"Content-Type": "application/json", "User-Agent": "opr-check"}
            return json.load(urllib.request.urlopen(urllib.request.Request(url, data and json.dumps(data).encode(), headers), timeout=60))
        except (OSError, ValueError) as e:
            why = e
            time.sleep(wait)
    raise Failed(f"NOT ANSWERED: {url}: {why}\nThis says nothing about OPR. Run it again later.")


def advisories():
    """Published weaknesses in every library of Cargo.lock, from osv.dev: whether a download contains it, and which version repairs it."""
    accepted, bad, lines, shipped = {e["id"] for e in tomllib.loads(read("security-exceptions.toml")).get("exception", [])}, 0, [], {}
    for lock in ("Cargo.lock", "crates/bench/Cargo.lock"):
        packages = [p for p in tomllib.loads(read(lock))["package"] if "source" in p]
        found = ask("https://api.osv.dev/v1/querybatch", {"queries": [{"package": {"ecosystem": "crates.io", "name": p["name"]}, "version": p["version"]} for p in packages]})["results"]
        for p, r in zip(packages, found, strict=True):
            for v in r.get("vulns", []):
                notice, name, old = ask(f"https://api.osv.dev/v1/vulns/{v['id']}"), p["name"], p["version"]
                about = [a for a in notice["affected"] if a["package"]["name"] == name]
                note = next((a["database_specific"]["informational"] for a in about if a.get("database_specific", {}).get("informational")), None)
                if notice.get("withdrawn") or v["id"].startswith("GHSA") and any(a.startswith("RUSTSEC") for a in notice.get("aliases", [])):
                    continue
                if note:  # nobody looks after it any more, for example: deny.toml decides about these
                    lines.append(f"note     {v['id']} {name} {old}: {note}")
                    continue
                if lock == "Cargo.lock" and not shipped:
                    for t in tomllib.loads(read("deny.toml"))["graph"]["targets"]:
                        for x in run("cargo", "tree", "--locked", "-p", "opr", "-e", "normal,no-proc-macro", "--target", t, "--prefix", "none", "--format", "{p}").splitlines():
                            shipped.setdefault(" ".join(x.split()[:2]), {})[t] = True
                where = shipped.get(f"{name} v{old}", []) if lock == "Cargo.lock" else []
                repaired = [e["fixed"] for a in about for g in a.get("ranges", []) for e in g["events"] if "fixed" in e]
                easy = [x for x in repaired if fits(x, old)]
                known = v["id"] in accepted and lock == "Cargo.lock"
                bad += not known or bool(easy)
                lines += [f"{'accepted' if known else 'NEW     '} {v['id']} {name} {old}: {notice.get('summary', '')}",
                          f"         {'in the downloads for ' + ', '.join(where) if where else 'in no download: only used to build, test or measure'} ({lock})",
                          f"         repaired in {', '.join(repaired) or 'no version yet'}" + (f": cargo update -p {name}@{old} --precise {easy[0]}" + (", and the exception goes" if known else "") if easy else ", which the libraries above it do not take yet" if repaired else ""),
                          f"         https://osv.dev/vulnerability/{v['id']}"]
    if bad:
        raise Failed("\n".join([*lines, "FAIL Only the owner decides about an exception: AGENTS.md, \"Security notices in dependencies\""]))
    return "\n".join([*lines, f"{sum(x.startswith('accepted') for x in lines)} accepted, none new"])


def own_tests():
    return run(sys.executable, "-m", "unittest", "tools/check_test.py")


def vendored_parley():
    """vendor/parley is parley from crates.io with one feature line changed (see Cargo.toml). Nothing else may differ."""
    here, version = ROOT / "vendor/parley", tomllib.loads(read("vendor/parley/Cargo.toml"))["package"]["version"]
    packed = urllib.request.urlopen(f"https://static.crates.io/crates/parley/parley-{version}.crate", timeout=60).read()
    skip, theirs = {".cargo_vcs_info.json", "Cargo.toml.orig", "Cargo.lock", ".cargo-ok"}, {}
    with tarfile.open(fileobj=io.BytesIO(packed)) as t:
        for m in t.getmembers():
            name = m.name.split("/", 1)[1]
            if m.isfile() and name not in skip and "tests" not in name.split("/"):
                theirs[name] = t.extractfile(m).read().decode().splitlines()
    mine = {p.relative_to(here).as_posix(): p.read_text(encoding="utf-8").splitlines() for p in here.rglob("*") if p.is_file()}
    said = [f"only in one of the two: {n}" for n in sorted(theirs.keys() ^ mine.keys())]
    for name in theirs.keys() & mine.keys():
        gone = [x for x in theirs[name] if x not in mine[name]]
        new = [x for x in mine[name] if x not in theirs[name] and not x.startswith("#")]
        if name == "Cargo.toml" and gone == ['complex-scripts = ["parley_engine/complex-scripts"]'] and new == ["complex-scripts = []"]:
            continue
        if gone or new:
            said.append(f"{name}: - {gone[:3]} + {new[:3]}")
    insist(said)


def extension_syntax():
    files = tracked("extension/*.js", "extension/*.mjs")
    with concurrent.futures.ThreadPoolExecutor() as pool:
        list(pool.map(lambda f: run("node", "--check", f), files))
    return f"{len(files)} files"


def extension_contents():
    """The manifest, the files it and the code name, and what the store entry says about both."""
    src, said = ROOT / "extension/src", []
    m, listing = json.loads(read("extension/src/manifest.json")), read("extension/store/listing.md")
    named = [*m["icons"].values(), *m["action"]["default_icon"].values(), m["background"]["service_worker"], m["side_panel"]["default_path"].split("?")[0]]
    said += [f"manifest.json names {n}, which does not exist" for n in named if not (src / n).is_file()]
    if len(m["description"]) > 132:
        said.append(f"the description has {len(m['description'])} characters; the store takes 132")
    if not re.fullmatch(r"\d+\.\d+\.\d+", m["version"]):
        said.append(f"version {m['version']}")
    # Every right is explained to the store, and nothing is explained that is not asked for.
    asked = {k for key in ("permissions", "optional_permissions", "host_permissions", "optional_host_permissions") for k in m.get(key, [])}
    explained = {p for line in re.findall(r"^\| (`.+?) \|", listing, re.M) for p in re.findall(r"`([^`]+)`", line) if not p.endswith((".png",)) and "/pictures/" not in p}
    if asked != explained:
        said.append(f"manifest.json asks for {sorted(asked - explained)} which store/listing.md does not explain; explained but not asked for: {sorted(explained - asked)}")
    if m["description"] not in listing:
        said.append("store/listing.md quotes another short description than manifest.json")
    for f in src.rglob("*"):
        if f.suffix not in (".js", ".html", ".css"):
            continue
        text = f.read_text(encoding="utf-8")
        for n in re.findall(r"""(?:from|import\(?)\s*['"](\.[^'"]+)['"]|(?:src|href)="(?!https?:|#|data:)([^"]+)"|url\((?!['"]?data:)['"]?([^'")]+)""", text):
            n = "".join(n)
            if not (f.parent / n).is_file():
                said.append(f"{f.relative_to(src).as_posix()} names {n}, which does not exist")
        # No code and no data from elsewhere: the store entry and the privacy page promise it.
        for url in re.findall(r"https?://[\w.-]+", text):
            if url not in ("http://www.w3.org",):
                said.append(f"{f.relative_to(src).as_posix()} names {url}")
    insist(said)
    return f"version {m['version']}, rights: {', '.join(sorted(asked))}"


def extension_unit():
    return run("node", "--test", "extension/test/unit.test.mjs")


def extension_package():
    """Two builds give the same bytes, and these hold src/ and the licence, no more and no less."""
    version = json.loads(read("extension/src/manifest.json"))["version"]
    package, sums = ROOT / f"extension/dist/opr-{version}.zip", []
    for _ in range(2):
        run("node", "extension/store/package.mjs")
        sums.append(hashlib.sha256(package.read_bytes()).hexdigest())
    src = {f.removeprefix("extension/src/"): (ROOT / f).read_bytes() for f in tracked("extension/src/*")} | {"LICENSE.txt": (ROOT / "LICENSE-MIT").read_bytes()}
    same = lambda a, b: a == b or a.replace(b"\r\n", b"\n") == b.replace(b"\r\n", b"\n")
    with zipfile.ZipFile(package) as z:
        packed = {n: z.read(n) for n in z.namelist()}
    said = [f"in the package or in src/, but not in both: {n}" for n in sorted(src.keys() ^ packed.keys())]
    said += [f"differs in the package: {n}" for n in src.keys() & packed.keys() if not same(src[n], packed[n])]
    if sums[0] != sums[1]:
        said.append("two builds differ")
    if package.stat().st_size > 1_000_000:
        said.append(f"{package.stat().st_size} bytes: something large came in")
    insist(said)
    commit = git("rev-parse", "HEAD") + ("" if clean() else " with uncommitted changes")
    (package.parent / "BUILD.json").write_text(json.dumps({"package": package.name, "sha256": sums[0], "bytes": package.stat().st_size, "commit": commit}, indent=1) + "\n", encoding="utf-8")
    return f"{package.name}, {package.stat().st_size} bytes, sha256 {sums[0]}, from {commit}"


def unpacked():
    """The package as a user gets it. The browser tests load this, not the sources. OPR_PACKAGE names one that was built before."""
    package, to = os.environ.get("OPR_PACKAGE"), ROOT / "extension/dist/unpacked"
    if not package:
        extension_package()
        package = ROOT / f"extension/dist/opr-{json.loads(read('extension/src/manifest.json'))['version']}.zip"
    print(f"     testing {Path(package).name}, sha256 {hashlib.sha256(Path(package).read_bytes()).hexdigest()}", flush=True)
    shutil.rmtree(to, ignore_errors=True)
    with zipfile.ZipFile(package) as z:
        z.extractall(to)
    return {"EXT": str(to)}


def browser_tests(*scripts):
    """Runs all of them even when one fails: one run has to tell everything."""
    env, said, bad = unpacked(), [], []
    if not CI:  # as the hosted computers are, without a graphics card: what fails there is to fail here first
        env |= {"SLOW": os.environ.get("SLOW", "1"), "FLAGS": os.environ.get("FLAGS", "--disable-gpu --disable-accelerated-video-encode")}
    for s in scripts:
        try:
            said.append(f"== {s}\n" + run("node", f"extension/test/{s.split()[0]}", *s.split()[1:], env=env))
        except Failed as e:
            said.append(f"== {s}\n{e}")
            bad.append(s)
    if bad:
        raise Failed("\n".join([*said, f"FAIL {', '.join(bad)}"]))
    return "\n".join(said)


def extension_smoke():
    return browser_tests("browser.mjs plain modes")


def extension_recorder():
    return browser_tests("ways.mjs", "browser.mjs")


def extension_pages():
    return browser_tests("insert.mjs", "panel.mjs", "onpage.mjs", "button.mjs", "again.mjs", "remake.mjs app 14 0.6", "edits.mjs")


def site_builds():
    """Builds the website from an invented release, without the network: its own check of the links runs, and what it links to here must exist."""
    with tempfile.TemporaryDirectory() as t:
        shutil.copytree(ROOT / "site", f"{t}/site", ignore=shutil.ignore_patterns("opr-film*"))
        for film in ("opr-film.mp4", "opr-film.av1.mp4"):
            Path(t, "site/static/video", film).write_bytes(b"")
        spec = importlib.util.spec_from_file_location("build", f"{t}/site/build.py")
        build = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(build)
        v, base = build.DESCRIBES, f"https://github.com/{REPO}/releases/download/"
        build.release = lambda day: {"version": v, "date": "2026-01-01", "assets": {n.format(v=v): [f"{base}v{v}/{n.format(v=v)}", 5_000_000] for n in DOWNLOADS}}
        kept, sys.argv = sys.argv, ["build.py", "--out", f"{t}/out"]
        try:
            build.main()
        except SystemExit as e:
            raise Failed(str(e))
        finally:
            sys.argv = kept
        said = [f"the website has no {p} any more" for p in PROMISED if not Path(t, "out", p, "index.html").is_file()]
        promised = {f"{base}v{v}/{n.format(v=v)}" for n in [*DOWNLOADS, "SHA256SUMS"]}
        for page in Path(t, "out").rglob("*.html"):
            text, name = page.read_text(encoding="utf-8"), page.relative_to(f"{t}/out").as_posix()
            said += [f"{name}: {{{{{n}}}}} was not filled in" for n in re.findall(r"\{\{(\w+)\}\}", text)]
            said += [f"{name}: links to {n}, which is not in this repository" for n in set(re.findall(rf"https://github\.com/{REPO}/blob/main/([^\"#]+)", text)) if not (ROOT / n).exists()]
            said += [f"{name}: offers {u}, which no release has" for u in set(re.findall(rf"{re.escape(base)}[^\"<\s]+", text)) - promised]
    here = tomllib.loads(read("Cargo.toml"))["workspace"]["package"]["version"]
    if tuple(map(int, v.split("."))) > tuple(map(int, here.split("."))):
        said.append(f"the website describes {v}, the program is {here}")
    insist(said)
    return f"describes {v}"


def packaging_files():
    """Scripts parse, tables are well formed, Unix scripts have Unix line ends, and the version stands where it has to."""
    said = []
    for f in [*tracked("*.sh"), ".githooks/pre-push"]:
        # With the shell the script asks for; dash where there is one, because a sh that is bash forgives what others do not.
        try:
            run(unix("bash" if "bash" in read(f).split("\n", 1)[0] else "dash"), "-n", f)
        except Failed as e:
            said.append(str(e))
    said += [f"{line.split()[-1]} has Windows line ends in git" for line in git("ls-files", "--eol", "*.sh", ".githooks/*").splitlines() if not line.startswith("i/lf")]
    for f in tracked("*.py"):
        try:
            compile(read(f), f, "exec")
        except SyntaxError as e:
            said.append(f"{f}: {e}")
    shell = shutil.which("pwsh") or shutil.which("powershell")
    for f in tracked("*.ps1") if shell else []:
        try:
            run(shell, "-NoProfile", "-Command", f"$e = $null; [void][Management.Automation.Language.Parser]::ParseFile('{ROOT / f}', [ref]$null, [ref]$e); if ($e) {{ $e; exit 1 }}")
        except Failed as e:
            said.append(str(e))
    plistlib.loads((ROOT / "packaging/macos/Info.plist").read_bytes())
    xml.etree.ElementTree.parse(ROOT / "packaging/linux/dev.opr.recorder.metainfo.xml")
    version = tomllib.loads(read("Cargo.toml"))["workspace"]["package"]["version"]
    if not re.search(rf"^## {re.escape(version)} \(", read("CHANGELOG.md"), re.M):
        said.append(f"Cargo.toml says {version}, and CHANGELOG.md has no entry for it")
    if any(p["version"] != version for p in tomllib.loads(read("Cargo.lock"))["package"] if p["name"] in ("opr", "opr-engine")):
        said.append("Cargo.lock has another version than Cargo.toml: run cargo check")
    insist(said)
    return f"version {version}"


def actionlint():
    """The pinned actionlint, fetched once and checked against its hash."""
    machine = {"amd64": "amd64", "x86_64": "amd64", "arm64": "arm64", "aarch64": "arm64"}[platform.machine().lower()]
    kind = f"{ {'win32': 'windows', 'darwin': 'darwin'}.get(sys.platform, 'linux') }_{machine}." + ("zip" if WINDOWS else "tar.gz")
    to = Path(os.environ.get("LOCALAPPDATA") or os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / f"opr-tools/actionlint-{ACTIONLINT}{'.exe' if WINDOWS else ''}"
    if not to.exists():
        packed = urllib.request.urlopen(f"https://github.com/rhysd/actionlint/releases/download/v{ACTIONLINT}/actionlint_{ACTIONLINT}_{kind}", timeout=60).read()
        if hashlib.sha256(packed).hexdigest() != ACTIONLINT_SHA256[kind]:
            raise Failed(f"actionlint {kind} is not the file that was expected")
        if WINDOWS:
            program = zipfile.ZipFile(io.BytesIO(packed)).read("actionlint.exe")
        else:
            with tarfile.open(fileobj=io.BytesIO(packed)) as t:
                program = t.extractfile("actionlint").read()
        to.parent.mkdir(parents=True, exist_ok=True)
        part = to.with_suffix(f".{os.getpid()}")
        part.write_bytes(program)
        part.chmod(part.stat().st_mode | stat.S_IXUSR)
        part.replace(to)
    return to


def workflows_valid():
    files = tracked(".github/workflows/*.yml")
    # Without shellcheck and pyflakes, which some computers have and others do not: everybody gets the same answer.
    run(actionlint(), "-shellcheck=", "-pyflakes=", *files)
    said = []
    for f in files:
        text = read(f)
        said += [f"{f}: {u} is not pinned to a commit with its version beside it" for u in re.findall(r"uses: +(\S+.*)", text) if not re.match(r"\./|\S+@[0-9a-f]{40} # v\d", u)]
        if "pull_request_target" in text:
            said.append(f"{f}: pull_request_target gives strangers' code the rights of this repository")
        if not re.search(r"^permissions:", text, re.M) or not re.search(r"^concurrency:", text, re.M):
            said.append(f"{f}: says nothing about its permissions or about concurrency")
        said += [f"{f}: a job without timeout-minutes can hang for six hours" for _ in range(len(re.findall(r"^    runs-on:", text, re.M)) - len(re.findall(r"^    timeout-minutes:", text, re.M)))]
    ci = read(".github/workflows/ci.yml")
    for name in REQUIRED:
        plain, system = name.split(" (")[0], re.search(r"\((.+)\)", name)
        if plain not in ci or system and system[1] not in ci:
            said.append(f"ci.yml has no job {name!r}, which main waits for")
    if "cancel-in-progress: true" in read(".github/workflows/release.yml"):
        said.append("release.yml: a release must not be cancelled by the next push")
    insist(said)
    return f"{len(files)} workflows"


def document_links():
    said = []
    for f in tracked("*.md"):
        if f.startswith("vendor/"):
            continue
        for n in re.findall(r"\]\(<?([^)\s>#]+)", re.sub(r"```.*?```|`[^`\n]*`", "", read(f), flags=re.S)):
            if not re.match(r"[a-z]+:", n) and not (ROOT / f).parent.joinpath(urllib.parse.unquote(n)).exists():
                said.append(f"{f} links to {n}, which does not exist")
    insist(said)


def hygiene():
    """What must never be pushed: keys, private addresses, forgotten conflicts, large files, and ways around these checks."""
    said, names = [], [n for n in CHANGED if (ROOT / n).is_file()]
    for n in names:
        data = (ROOT / n).read_bytes()
        if len(data) > 1_500_000:
            said.append(f"{n}: {len(data)} bytes")
        if re.search(rb"^(<{7} |>{7} )", data, re.M):
            said.append(f"{n}: an unfinished merge")
        if re.search(rb"gh[pousr]_[A-Za-z0-9]{30}|github_pat_\w{40}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----\s+[A-Za-z0-9+/]{20}", data):
            said.append(f"{n}: looks like a key or a token")
    private = git("config", "--get", "user.email") if not CI else ""
    for line in git("log", "--format=%h%x00%ae%x00%ce%x00%B%x01", "HEAD", "--not", "--remotes").split("\x01"):  # those that nobody has yet
        if line.strip():
            commit, author, committer, message = line.strip().split("\0")
            if private.endswith("users.noreply.github.com") and not all(a.endswith(("users.noreply.github.com", "noreply@github.com")) for a in (author, committer)):
                said.append(f"commit {commit} carries another address than the no-reply one of this repository")
            if not CI and re.search(r"\[(skip ci|ci skip|no ci|skip actions)\]", message):
                said.append(f"commit {commit} skips CI by hand: ci.yml already leaves out what a change does not touch")
    insist(said)
    return f"{len(names)} files"


# name: (areas, only with --full, uses the processor for long, function)
CHECKS = {
    "hygiene": (["all"], False, False, hygiene),
    "docs": (["docs"], False, False, document_links),
    "workflows": (["workflows"], False, False, workflows_valid),
    "packaging": (["packaging"], False, False, packaging_files),
    "site": (["site", "docs"], False, False, site_builds),
    "extension-syntax": (["extension"], False, False, extension_syntax),
    "extension-contents": (["extension"], False, False, extension_contents),
    "extension-unit": (["extension"], False, False, extension_unit),
    "extension-package": (["extension"], False, True, extension_package),
    "extension-smoke": (["extension"], False, True, extension_smoke),
    "extension-recorder": (["extension"], True, True, extension_recorder),
    "extension-pages": (["extension"], False, True, extension_pages),
    "desktop-format": (["desktop"], False, False, desktop_format),
    "desktop-lint": (["desktop"], False, True, desktop_lint),
    "desktop-tests": (["desktop"], True, True, desktop_tests),
    "bench": (["bench", "desktop"], True, True, bench_compiles),
    "vendor": (["licences"], True, False, vendored_parley),
    "licences": (["licences"], True, False, licences),
    "exceptions": (["licences"], False, False, exceptions),
    "advisories": (["licences"], True, False, advisories),
    "own-tests": (["workflows"], False, False, own_tests),
}
INSTEAD = {"extension-smoke": "extension-recorder"}  # the full one contains the quick one


# ---- what changed ----

def clean():
    return not git("status", "--porcelain")


def find_base(given):
    """The commit up to which GitHub has everything already, on whichever branch: what came before was checked when it was pushed."""
    if given and set(given) != {"0"}:
        return given if subprocess.run(["git", "cat-file", "-e", given + "^{commit}"], cwd=ROOT, capture_output=True).returncode == 0 else None
    new = git("rev-list", "--topo-order", "--reverse", "HEAD", "--not", "--remotes").splitlines()
    first = subprocess.run(["git", "rev-parse", "-q", "--verify", (new[0] + "^") if new else "HEAD"], cwd=ROOT, capture_output=True, text=True)
    return first.stdout.strip() or None


def changes(base):
    if not base:
        return git("ls-files").splitlines()
    return sorted({*git("diff", "--name-only", "--no-renames", base).splitlines(), *git("ls-files", "--others", "--exclude-standard").splitlines()})


def areas_of(files):
    matches = lambda f, patterns: any(fnmatch.fnmatch(f, p) for p in patterns)
    found = set()
    for f in files:
        mine = {a for a, patterns in AREAS.items() if matches(f, patterns)}
        found |= set(AREAS) if not mine or matches(f, SHARED) else mine
    if not (ROOT / "extension").exists():
        found.discard("extension")
    return found


def chosen(areas, full):
    names = [n for n, (a, slow, _, _) in CHECKS.items() if (full or not slow) and (a == ["all"] or areas & set(a))]
    return [n for n in names if INSTEAD.get(n) not in names]


# ---- running ----

def one(name):
    began = time.time()
    try:
        said, ok = CHECKS[name][3]() or "", True
    except Failed as e:
        said, ok = str(e), False
    except Exception as e:  # a check that breaks has not passed
        said, ok = f"{type(e).__name__}: {e}", False
    out = ROOT / "target/check"
    out.mkdir(parents=True, exist_ok=True)
    (out / f"{name}.log").write_text(said, encoding="utf-8")
    note = said.strip().splitlines()[-1][:110] if ok and said.strip() and not CHECKS[name][2] else ""
    print(f"{'ok  ' if ok else 'FAIL'} {name:<19}{time.time() - began:6.1f} s  {note}", flush=True)
    return name, ok, said


def execute(names):
    began, results = time.time(), []
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        quick = [pool.submit(one, n) for n in names if not CHECKS[n][2]]
        results = [q.result() for q in quick]
    slow = [n for n in names if CHECKS[n][2]]
    if all(ok for _, ok, _ in results):
        results += [one(n) for n in slow]  # one after the other: they need the processor for themselves
    elif slow:
        print(f"     not started, because of the above: {', '.join(slow)}")
    bad = [(n, said) for n, ok, said in results if not ok]
    for name, said in bad:
        lines = said.strip().splitlines()
        # The lines that say what is wrong first: a long output ends with a summary, not with the reason.
        found = [i for i, x in enumerate(lines) if re.search(r"FAIL|^error|\berror\[|panicked|^not ok|^Diff in", x)][:12]
        reasons = [x for i in found for x in lines[i:i + 4]]  # what was seen stands below what went wrong
        last = 400 if os.environ.get("CI") else 40  # on GitHub nobody can open the file
        print(f"\n---- {name} (all of it: target/check/{name}.log)")
        print("\n".join(dict.fromkeys(reasons + lines[-last:] if len(lines) > last + 20 else lines)))
    print(f"\n{len(results) - len(bad)} of {len(results)} checks passed in {time.time() - began:.0f} s" + (f". Failed: {', '.join(n for n, _ in bad)}" if bad else ""))
    return not bad


def stamp():
    return ROOT / git("rev-parse", "--absolute-git-dir") / "opr-checked"


def known(full):
    """Whether exactly these files passed already, with at least these checks."""
    try:
        return clean() and json.loads(stamp().read_text()) in ([git("rev-parse", "HEAD^{tree}"), True], [git("rev-parse", "HEAD^{tree}"), full])
    except (OSError, ValueError):
        return False


# ---- releases ----

def downloads(folder, version):
    """Exactly the files a release has, each with its line in SHA256SUMS. Says for each what it is."""
    folder, wanted = Path(folder), {n.format(v=version) for n in DOWNLOADS}
    there = {f.name for f in folder.iterdir()} - {"BUILD.json"}
    insist([f"missing or not expected: {n}" for n in sorted((wanted | {"SHA256SUMS"}) ^ there)])
    sums = {name.lstrip("*"): digest for digest, name in (line.split() for line in (folder / "SHA256SUMS").read_text().splitlines())}
    insist([f"SHA256SUMS lists other files than there are: {sorted(sums.keys() ^ wanted)}"] if sums.keys() != wanted else [])
    insist([f"{n} is not what SHA256SUMS says" for n in wanted if hashlib.sha256((folder / n).read_bytes()).hexdigest() != sums[n]])
    insist([f"{n} has only {(folder / n).stat().st_size} bytes" for n in wanted if (folder / n).stat().st_size < 1_000_000])
    return "\n".join(f"{sums[n]}  {n}  {(folder / n).stat().st_size}" for n in sorted(wanted))


def release(tag):
    """Whether this very commit may become that release."""
    said, extension = [], tag.startswith("ext-v")
    version = tag.removeprefix("ext-v" if extension else "v")
    if not clean():
        said.append("there are changes that are not committed")
    if extension:
        here = json.loads(read("extension/src/manifest.json"))["version"]
    else:
        here = tomllib.loads(read("Cargo.toml"))["workspace"]["package"]["version"]
        entry = re.search(rf"^## {re.escape(version)} \((\d{{4}}-\d\d-\d\d)\)", read("CHANGELOG.md"), re.M)
        if not entry:
            said.append(f"CHANGELOG.md has no entry '## {version} (YYYY-MM-DD)'")
        described = re.search(r'^DESCRIBES = "(.+?)"', read("site/build.py"), re.M)[1]
        if described != version:
            said.append(f"site/build.py describes {described}")
    if here != version:
        said.append(f"the tag is {tag}, the version in the source is {here}")
    exists = subprocess.run(["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}^{{commit}}"], cwd=ROOT, capture_output=True, text=True).stdout.strip()
    if exists and exists != git("rev-parse", "HEAD"):
        said.append(f"{tag} exists already and is another commit: a published tag is never moved")
    if not extension:
        try:
            exceptions(tag)
        except Failed as e:
            said.append(str(e))
    if not extension and subprocess.run(["git", "merge-base", "--is-ancestor", "HEAD", "origin/main"], cwd=ROOT).returncode:
        said.append("this commit is not on main")
    insist(said)
    return f"{tag}: commit {git('rev-parse', 'HEAD')}, files {git('rev-parse', 'HEAD^{tree}')}"


def live():
    """What everybody gets, without signing in."""
    get = lambda url: urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "opr-check"}), timeout=120)
    latest = json.load(get(f"https://api.github.com/repos/{REPO}/releases/latest"))
    version, said = latest["tag_name"].removeprefix("v"), []
    with tempfile.TemporaryDirectory() as t:
        for a in latest["assets"]:
            Path(t, a["name"]).write_bytes(get(a["browser_download_url"]).read())
        print(downloads(t, version))
    seen, todo, offered = set(), [SITE, *(SITE + p for p in PROMISED)], set()
    while todo:
        url = todo.pop()
        if url in seen:
            continue
        seen.add(url)
        try:
            page = get(url)
        except OSError as e:
            said.append(f"{url}: {e}")
            continue
        if "html" in page.headers.get("Content-Type", ""):
            text = page.read().decode()
            offered |= set(re.findall(rf"https://github\.com/{REPO}/releases/download/[^\"<\s]+", text))
            todo += [u for u in (urllib.parse.urljoin(url, n) for n in re.findall(r'(?:href|src|poster)="([^"#]+)', text)) if u.startswith(SITE)]
    there = {a["browser_download_url"] for a in latest["assets"]}
    said += [f"the website offers {u}, which is not in the latest release" for u in sorted(offered - there)]
    insist(said)
    return f"release {version} and {len(seen)} addresses of the website are right"


def pre_push():
    """Called by .githooks/pre-push. Git says on the standard input what is being pushed."""
    global BASE, CHANGED
    head = git("rev-parse", "HEAD")
    for line in sys.stdin.read().splitlines():
        local, sha, remote, old = line.split()
        if set(sha) == {"0"} or re.search(r"/gh-pages(-next)?$", remote):
            continue  # a deletion; the website, which site/publish.sh has built and checked
        if remote.startswith("refs/tags/"):
            print(release(remote.removeprefix("refs/tags/")))
            continue
        if git("rev-parse", sha + "^{commit}") != head:
            raise Failed(f"{local} is not what is checked out here, so it can't be checked. Check it out and push from there.")
        left = [x[3:] for x in run("git", "status", "--porcelain").splitlines()]
        if left:
            raise Failed("These files are not in the commits, so what you push is not what you have here. Commit, stash or ignore them:\n  " + "\n  ".join(left[:15]))
        if known(False):
            print("these files passed the checks already")
            continue
        BASE = find_base(old)
        CHANGED = changes(BASE)
        if not execute(chosen(areas_of(CHANGED), False)):
            return False
        stamp().write_text(json.dumps([git("rev-parse", "HEAD^{tree}"), False]))
    return True


def main():
    global BASE, CHANGED
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for flag in ("--full", "--all", "--list", "--install", "--live", "--plan", "--light", "--pre-push"):
        ap.add_argument(flag, action="store_true", help=argparse.SUPPRESS)
    for flag in ("--release", "--base"):
        ap.add_argument(flag, help=argparse.SUPPRESS)
    ap.add_argument("--only", nargs="+", choices=CHECKS, metavar="NAME", help=argparse.SUPPRESS)
    ap.add_argument("--downloads", nargs=2, help=argparse.SUPPRESS)
    args = ap.parse_args()
    if args.pre_push:
        return pre_push()
    if args.install:
        # For this checkout alone, not for others of the same repository and not for other repositories.
        git("config", "extensions.worktreeConfig", "true")
        git("config", "--worktree", "core.hooksPath", ".githooks")
        print("The quick checks now run before every push from here. Once without them: git push --no-verify")
        return True
    if args.release or args.downloads or args.live:
        print(release(args.release) if args.release else downloads(*args.downloads) if args.downloads else live())
        return True
    BASE = find_base(args.base)
    CHANGED = changes(BASE)
    areas = set(AREAS) - (set() if (ROOT / "extension").exists() else {"extension"}) if args.all else areas_of(CHANGED)
    if args.plan:
        lines = [f"{a}={'true' if a in areas else 'false'}" for a in AREAS]
        print("\n".join(lines))
        with open(os.environ.get("GITHUB_OUTPUT", os.devnull), "a") as f:
            f.write("\n".join(lines) + "\n")
        return True
    names = args.only or [n for n in chosen(areas, args.full) if not (args.light and CHECKS[n][2])]  # --light: what takes seconds, for the first job of CI
    if args.list:
        print(f"{len(CHANGED)} files changed since {BASE and BASE[:7]}: {', '.join(sorted(areas)) or 'nothing'}")
        print("\n".join(f"  {'*' if n in names else ' '} {n:<19} {'only with --full  ' if slow else '                  '} for {', '.join(a)}" for n, (a, slow, _, _) in CHECKS.items()) + "\n* would run now")
        return True
    if not args.only and known(args.full):
        print("These files passed these checks already.")
        return True
    ok = execute(names)
    if ok and not args.only and not args.light and clean():
        stamp().write_text(json.dumps([git("rev-parse", "HEAD^{tree}"), args.full]))
    return ok


BASE, CHANGED = None, []
if __name__ == "__main__":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    try:
        sys.exit(0 if main() else 1)
    except Failed as e:
        sys.exit(f"FAIL {e}")
