"""Starts the finished downloads of one system and records with each: python packaging/try.py <folder with the downloads> <version> <output folder>

For release.yml: every file runs on a hosted computer of its own kind before a release can exist. Never run it on a computer in
use: it presses shortcuts and records the screen. The recordings are decoded by a later job; the pictures are there to be looked at.
Needs Pillow, on Linux also xdotool and an X server, and permission to record the screen on a Mac (GitHub's images grant it).
"""
import bz2, hashlib, json, os, platform, plistlib, re, shutil, struct, subprocess, sys, time, urllib.request, zipfile
from pathlib import Path

SYSTEM = platform.system()
ARM = platform.machine().lower() in ("arm64", "aarch64")
SECONDS = 12
# Something that moves, so that there is something to record.
MOVING = """
import time, tkinter as tk
root = tk.Tk(); root.geometry("640x360+40+40"); root.attributes("-topmost", True)
canvas = tk.Canvas(root, width=640, height=360, bg="white"); canvas.pack()
box = canvas.create_rectangle(0, 150, 60, 210, fill="red"); text = canvas.create_text(320, 60, font=("Helvetica", 40))
def step():
    x = time.time() * 200 % 580
    canvas.coords(box, x, 150, x + 60, 210); canvas.itemconfig(text, text=f"{time.time() % 1000:.2f}"); root.after(15, step)
step(); root.mainloop()
"""


def run(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout.strip()


def unpack(file, version, work):
    """The command that starts the program in a download."""
    work.mkdir(parents=True)
    if file.suffix == ".zip":
        zipfile.ZipFile(file).extractall(work)
        program = work / "opr.exe"
        head = program.read_bytes()[:4096]
        machine = struct.unpack_from("<H", head, struct.unpack_from("<I", head, 60)[0] + 4)[0]
        assert machine == (0xAA64 if ARM else 0x8664), f"built for {machine:#x}"
        found = run("powershell", "-NoProfile", "-Command", f"(Get-Item '{program}').VersionInfo.ProductVersion")
    elif file.suffix == ".dmg":
        run("hdiutil", "attach", "-quiet", "-nobrowse", "-mountpoint", str(work), str(file))
        app = Path("/Applications/OPR.app")
        run("cp", "-R", str(work / "OPR.app"), str(app))
        run("hdiutil", "detach", "-quiet", str(work))
        run("codesign", "--verify", "--strict", str(app))
        program = app / "Contents/MacOS/opr"
        assert run("lipo", "-archs", str(program)) == ("arm64" if ARM else "x86_64")
        found = plistlib.loads((app / "Contents/Info.plist").read_bytes())["CFBundleShortVersionString"]
        # Once the way people start it. The recording below starts the program itself: it then has the permission of this script.
        run("open", str(app))
        time.sleep(8)
        run("pkill", "-x", "opr")
        time.sleep(2)
    elif file.suffix == ".xz":
        run("tar", "-xJf", str(file), "-C", str(work))
        program = next(work.glob("*/opr"))
        found = program.parent.name.split("-")[1]
    else:
        program = work / "OPR.AppImage"
        shutil.copy(file, program)
        program.chmod(0o755)
        found = file.name.split("-")[1]
    assert found == version, f"{file.name} says {found}, not {version}"
    assert (list(work.rglob("THIRD-PARTY-LICENSES.md")) or file.suffix in (".dmg", ".AppImage")), "no licences"
    return [str(program)]


def press():
    """Ctrl+Alt+R, from the keyboard as far as the system can tell."""
    if SYSTEM == "Windows":
        import ctypes
        for up in (0, 2):
            for key in (0x11, 0x12, ord("R")):
                ctypes.windll.user32.keybd_event(key, 0, up, 0)
    elif SYSTEM == "Darwin":
        run("osascript", "-e", 'tell application "System Events" to key code 15 using {control down, option down}')
    else:
        run("xdotool", "key", "ctrl+alt+r")


def picture(path):
    from PIL import ImageGrab
    ImageGrab.grab().save(path)


def openh264(data):
    """What the button in OPR downloads on a Linux without an encoder, checked against the hash in OPR's source."""
    source = (Path(__file__).parent.parent / "crates/engine/src/platform/h264lib.rs").read_text(encoding="utf-8")
    name, digest = next(b for b in re.findall(r'file: "(libopenh264[^"]+)".*?bz2_sha256: "(\w+)"', source, re.S) if ("arm64" in b[0]) == ARM)
    packed = urllib.request.urlopen(f"http://ciscobinary.openh264.org/{name}.bz2", timeout=60).read()
    assert hashlib.sha256(packed).hexdigest() == digest
    data.mkdir(parents=True)
    (data / name).write_bytes(bz2.decompress(packed))


def record(file, version, out):
    name = file.name.removeprefix(f"OPR-{version}-")
    print(f"{file.name}: {file.stat().st_size} bytes, sha256 {hashlib.sha256(file.read_bytes()).hexdigest()}", flush=True)
    work = out.parent / ("try-" + name)
    command = unpack(file, version, work / "program")
    config, videos = work / "config", work / "videos"
    config.mkdir()
    videos.mkdir()
    (config / "settings.json").write_text(json.dumps({"countdown": False, "folder": str(videos)}))
    env = os.environ | {"OPR_CONFIG_DIR": str(config), "OPR_DATA_DIR": str(work / "data")}
    if SYSTEM == "Linux":
        openh264(work / "data")
    with open(out / f"{name}.log", "w") as log:
        program = subprocess.Popen(command, env=env, stdout=log, stderr=log)
        try:
            time.sleep(8)
            picture(out / f"{name}-1-started.png")
            press()
            time.sleep(SECONDS / 2)
            picture(out / f"{name}-2-recording.png")
            time.sleep(SECONDS / 2)
            press()
            time.sleep(6)
            picture(out / f"{name}-3-finished.png")
            assert program.poll() is None, f"the program ended with {program.returncode}"
        finally:
            program.terminate()
    files = list(videos.glob("*.mp4"))
    assert len(files) == 1, f"{len(files)} recordings"
    assert json.loads((config / "settings.json").read_text())["active"] is None, "the recording was not finished"
    shutil.copy(files[0], out / f"{name}.mp4")
    print(f"  recorded {files[0].stat().st_size} bytes", flush=True)


def main():
    assert os.environ.get("GITHUB_ACTIONS") == "true", "only for a hosted computer: this takes over the keyboard and the screen"
    downloads, version, out = Path(sys.argv[1]).resolve(), sys.argv[2], Path(sys.argv[3]).resolve()
    out.mkdir(parents=True)
    files = sorted(downloads.glob("OPR-*"))
    assert files, "nothing to try"
    moving = subprocess.Popen([sys.executable, "-c", MOVING])
    try:
        time.sleep(3)
        for file in files:
            record(file, version, out)
        assert moving.poll() is None, "the moving window did not stay open"
    finally:
        moving.kill()


if __name__ == "__main__":
    main()
