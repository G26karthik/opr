#!/usr/bin/env python3
"""The scripts that drive the application refuse every build that could reach the user's screen or devices, before
anything is started. Runs on any system, opens no window and starts no program: everything that would is replaced."""
import ctypes
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.dont_write_bytecode = True
# The scripts are for Windows and some need numpy; only what runs before a refusal has to be real.
if os.name != "nt":
    ctypes.WinDLL = lambda *a, **k: mock.MagicMock()
    ctypes.WINFUNCTYPE = ctypes.CFUNCTYPE
sys.modules.setdefault("numpy", mock.MagicMock())
os.environ.setdefault("CARGO_TARGET_DIR", "unused")

import app_presenter
import live
import liveproc
import startup


def refused(words, call, *args):
    try:
        call(*args)
    except SystemExit as e:
        assert words in str(e), e
        print("refused:", e)
        return
    raise AssertionError(f"not refused: {call.__name__}{args}")


def main():
    nothing = AssertionError("a program was started")
    with tempfile.TemporaryDirectory() as tmp, mock.patch.object(subprocess, "Popen", side_effect=nothing), \
            mock.patch.object(subprocess, "run", side_effect=nothing):
        tmp = Path(tmp)
        release, driven = tmp / "opr.exe", tmp / "driven.exe"
        release.write_bytes(b"MZ an ordinary or released build, opr-test-camera included")
        driven.write_bytes(b"MZ ... opr-test-sources-only ...")
        # A variable that is merely there, or says no, is no leave.
        for env in ({}, {"GITHUB_ACTIONS": ""}, {"GITHUB_ACTIONS": "false"}, {"OPR_TEST_DEVICES": "1"}):
            with mock.patch.dict(os.environ, env, clear=True):
                words = "build it with --features test-devices"
                refused(words, liveproc.require_test_devices, release)
                refused(words, startup.start, release, tmp / "cfg")
                refused(words, startup.one_launch, release, tmp / "cfg")
                refused(words, live.OprApp("Automatic", release).launch, str(tmp / "a" / "rec.mp4"), 30)
                refused(words, app_presenter.session, release, tmp / "out")
                for mode in ("launch", "record"):
                    with mock.patch.object(sys, "argv", ["startup.py", mode, str(release), "--out", str(tmp / "s")]):
                        refused(words, startup.main)
                assert liveproc.require_test_devices(driven) == driven.resolve()
        assert not (tmp / "cfg").exists() and not (tmp / "out").exists() and not (tmp / "s").exists()
        # Recording the real screen (live.py run, every recorder) takes the owner's word.
        for env in ({}, {"OPR_TEST_DEVICES": "0"}, {"GITHUB_ACTIONS": "false"}):
            with mock.patch.dict(os.environ, env, clear=True):
                refused("records the real screen", liveproc.require_leave)
                with mock.patch.object(sys, "argv", ["live.py", "run"]), mock.patch.object(live, "screen_spent", lambda: 0.0):
                    refused("records the real screen", live.main)
        with mock.patch.dict(os.environ, {"OPR_TEST_DEVICES": "1"}, clear=True):
            liveproc.require_leave()
        with mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}, clear=True):
            liveproc.require_leave()
            liveproc.require_test_devices(release)
    print("refusals ok")


if __name__ == "__main__":
    main()
