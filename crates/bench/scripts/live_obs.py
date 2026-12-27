"""OBS Studio as a benchmark recorder: portable install, prepared profile and scene collection,
controlled through its built-in obs-websocket (v5, no password, localhost only)."""
import base64, json, os, queue, socket, struct, subprocess, threading, time
from pathlib import Path

from liveproc import monitor_interface

PORT = 4455
# Both profiles: 1920x1080 canvas and output, 30 fps (set per run), BT.709 limited range, 48 kHz stereo.
PROFILES = {
    # Nothing but the recording folder: OBS decides (simple mode, "same as stream" quality, its default encoder).
    "default": "",
    # Advanced output, AMD hardware H.264 (the same silicon the OPR hardware path uses), constant QP.
    # The same on a computer without a hardware encoder.
    "x264": "[Output]\nMode=Advanced\n[AdvOut]\nRecType=Standard\nRecEncoder=obs_x264\nRecFormat2=mp4\nRecTracks=1\nRecAudioEncoder=ffmpeg_aac\nApplyServiceSettings=false\n",
    "quality": "[Output]\nMode=Advanced\n[AdvOut]\nRecType=Standard\nRecEncoder=h264_texture_amf\nRecFormat2=mp4\nRecTracks=1\nRecAudioEncoder=ffmpeg_aac\nApplyServiceSettings=false\n",
}
ENCODERS = {"quality": {"rate_control": "CQP", "cqp": 24, "preset": "balanced", "bf": 0, "keyint_sec": 5},
            "x264": {"rate_control": "CRF", "crf": 23, "preset": "veryfast", "keyint_sec": 5}}
SETTINGS = {
    "x264": "OBS portable, advanced output, x264 CRF 23 veryfast (its default preset), keyframe 5 s, MP4, Display Capture (cursor off) + Desktop Audio, minimised to tray",
    "default": "OBS 33 portable, simple output with no output settings in the profile (OBS defaults), Display Capture (WGC, cursor off) + Desktop Audio, minimised to tray",
    "quality": "OBS 33 portable, advanced output, h264_texture_amf CQP 24 balanced, keyframe 5 s, MP4, Display Capture (WGC, cursor off) + Desktop Audio, minimised to tray",
}


class Socket:
    def __init__(self):
        self.s = socket.create_connection(("127.0.0.1", PORT), timeout=2)
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall(("GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: %s\r\n"
                        "Sec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: obswebsocket.json\r\n\r\n" % key).encode())
        head = b""
        while b"\r\n\r\n" not in head:
            head += self.s.recv(1)
        if b" 101 " not in head.split(b"\r\n")[0]:
            raise ConnectionError(head.decode(errors="replace"))
        self.s.settimeout(None)
        self.inbox = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _exact(self, n):
        data = b""
        while len(data) < n:
            chunk = self.s.recv(n - len(data))
            if not chunk:
                raise ConnectionError("closed")
            data += chunk
        return data

    def _read(self):
        try:
            while True:
                b0, b1 = self._exact(2)
                n = b1 & 0x7F
                n = struct.unpack(">H", self._exact(2))[0] if n == 126 else struct.unpack(">Q", self._exact(8))[0] if n == 127 else n
                payload = self._exact(n)
                if b0 & 0xF == 1:
                    self.inbox.put((time.perf_counter(), json.loads(payload)))
                elif b0 & 0xF == 9:
                    self.s.sendall(bytes([0x8A, 0x80]) + os.urandom(4))
                elif b0 & 0xF == 8:
                    return
        except (OSError, ConnectionError):
            self.inbox.put(None)

    def send(self, message):
        data = json.dumps(message).encode()
        mask = os.urandom(4)
        n = len(data)
        head = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n))
        self.s.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))


class Obs:
    audio = True

    def __init__(self, profile, scratch, tray=True):
        self.profile, self.root, self.tray = profile, Path(scratch) / "obs", tray
        self.settings = SETTINGS[profile] if tray else SETTINGS[profile].replace("minimised to tray", "its window and preview open")
        self.events = []

    # -- configuration ------------------------------------------------------
    def prepare(self, out_dir, fps):
        cfg = self.root / "config" / "obs-studio"
        (cfg / "basic" / "profiles" / self.profile).mkdir(parents=True, exist_ok=True)
        (cfg / "basic" / "scenes").mkdir(parents=True, exist_ok=True)
        (cfg / "plugin_config" / "obs-websocket").mkdir(parents=True, exist_ok=True)
        # Left behind when a run had to be ended: OBS would ask about it in a dialog and wait.
        for marker in (cfg / ".sentinel").glob("run_*"):
            marker.unlink()
        # Without this plugin OBS cannot open a camera; a microphone would have to be in the collection below.
        for plugin in (self.root / "obs-plugins" / "64bit").glob("win-dshow*"):
            plugin.unlink()
        folder = str(out_dir).replace("\\", "/")
        profile = cfg / "basic" / "profiles" / self.profile
        if self.profile == "default":
            output = f"[SimpleOutput]\nFilePath={folder}\n"
        else:
            output = PROFILES[self.profile].replace("[AdvOut]\n", f"[AdvOut]\nRecFilePath={folder}\n")
            (profile / "recordEncoder.json").write_text(json.dumps(ENCODERS[self.profile]))
        video = ("[General]\nName=%s\n[Video]\nBaseCX=1920\nBaseCY=1080\nOutputCX=1920\nOutputCY=1080\nFPSType=0\nFPSCommon=%d\n"
                 "ColorFormat=NV12\nColorSpace=709\nColorRange=Partial\n[Audio]\nSampleRate=48000\nChannelSetup=Stereo\n" % (self.profile, fps))
        (profile / "basic.ini").write_text(video + output)
        (cfg / "basic" / "scenes" / "livebench.json").write_text(json.dumps(self.collection()))
        (cfg / "plugin_config" / "obs-websocket" / "config.json").write_text(json.dumps(
            {"alerts_enabled": False, "auth_required": False, "first_load": False, "server_enabled": True, "server_port": PORT, "server_password": ""}))
        user = ("[General]\nFirstRun=true\nConfirmOnExit=false\nEnableAutoUpdates=false\nCheckForUpdates=false\nHotkeyFocusType=NeverDisableHotkeys\n"
                "[BasicWindow]\nSysTrayEnabled=true\nSysTrayWhenStarted=%s\nShowStatusBar=false\n"
                "[Basic]\nProfile=%s\nProfileDir=%s\nSceneCollection=livebench\nSceneCollectionFile=livebench\nConfigOnNewProfile=false\n" % (str(self.tray).lower(), self.profile, self.profile))
        for name in ("user.ini", "global.ini"):
            (cfg / name).write_text(user)

    def collection(self):
        item = {"name": "Display", "source_uuid": "00000000-0000-4000-8000-000000000001", "visible": True, "locked": False, "id": 1,
                "pos": {"x": 0.0, "y": 0.0}, "scale": {"x": 1.0, "y": 1.0}, "rot": 0.0, "bounds_type": 0, "bounds": {"x": 0.0, "y": 0.0}}
        display = {"id": "monitor_capture", "versioned_id": "monitor_capture", "name": "Display", "uuid": item["source_uuid"], "enabled": True,
                   "settings": {"monitor_id": monitor_interface(), "method": 2, "capture_cursor": False}, "mixers": 0, "muted": False, "volume": 1.0}
        scene = {"id": "scene", "versioned_id": "scene", "name": "Scene", "uuid": "00000000-0000-4000-8000-000000000002", "enabled": True,
                 "settings": {"items": [item], "id_counter": 1}, "mixers": 0, "muted": False, "volume": 1.0}
        desktop = {"id": "wasapi_output_capture", "versioned_id": "wasapi_output_capture", "name": "Desktop Audio",
                   "uuid": "00000000-0000-4000-8000-000000000003", "enabled": True, "settings": {"device_id": "default"},
                   "mixers": 255, "muted": False, "volume": 1.0}
        return {"current_scene": "Scene", "current_program_scene": "Scene", "scene_order": [{"name": "Scene"}], "name": "livebench",
                "sources": [display, scene], "groups": [], "quick_transitions": [], "transitions": [], "DesktopAudioDevice1": desktop}

    # -- driver interface ---------------------------------------------------
    def launch(self, out, fps):
        self.out_dir = Path(out).parent / "obs-out"
        self.out_dir.mkdir(parents=True, exist_ok=True)
        self.prepare(self.out_dir, fps)
        exe = self.root / "bin" / "64bit" / "obs64.exe"
        self.proc = subprocess.Popen([str(exe), *(["--minimize-to-tray"] if self.tray else []), "--disable-shutdown-check", "--disable-updater", "--profile", self.profile,
                                      "--collection", "livebench"], cwd=exe.parent, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        end = time.time() + 90
        while True:
            try:
                self.ws = Socket()
                break
            except OSError:
                if time.time() > end or self.proc.poll() is not None:
                    raise RuntimeError("OBS websocket never came up")
                time.sleep(0.5)
        self.ws.send({"op": 1, "d": {"rpcVersion": 1, "eventSubscriptions": 1 << 6}})
        self.wait(lambda m: m["op"] == 2, 20)
        time.sleep(2)  # the capture source starts after the window is up

    def wait(self, pred, timeout):
        end = time.perf_counter() + timeout
        while (left := end - time.perf_counter()) > 0:
            try:
                item = self.ws.inbox.get(timeout=left)
            except queue.Empty:
                break
            if item is None:
                raise ConnectionError("OBS closed the websocket")
            if pred(item[1]):
                return item
        raise TimeoutError("no matching websocket message")

    def request(self, kind):
        self.ws.send({"op": 6, "d": {"requestType": kind, "requestId": kind}})
        return self.wait(lambda m: m["op"] == 7 and m["d"]["requestId"] == kind, 20)[1]["d"]

    def go(self, sampler):
        sampler.root = self.proc.pid
        answer = self.request("StartRecord")
        if not answer["requestStatus"]["result"]:
            raise RuntimeError(f"StartRecord: {answer['requestStatus']}")
        self.wait(lambda m: m["op"] == 5 and m["d"]["eventType"] == "RecordStateChanged" and m["d"]["eventData"]["outputState"] == "OBS_WEBSOCKET_OUTPUT_STARTED", 30)

    def stop(self):
        self.ws.send({"op": 6, "d": {"requestType": "StopRecord", "requestId": "stop"}})
        done = self.wait(lambda m: m["op"] == 5 and m["d"]["eventType"] == "RecordStateChanged" and m["d"]["eventData"]["outputState"] == "OBS_WEBSOCKET_OUTPUT_STOPPED", 120)
        self.path = done[1]["d"]["eventData"].get("outputPath")
        return bool(self.path)

    def file(self):
        return self.path

    def close(self):
        if getattr(self, "proc", None) and self.proc.poll() is None:
            subprocess.run(["taskkill", "/PID", str(self.proc.pid)], capture_output=True)  # WM_CLOSE: OBS shuts down by itself
            try:
                self.proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                self.proc.kill()
