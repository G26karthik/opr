"""Writes every PNG entry of a Windows .ico as <size>.png into a directory (no image library needed)."""
import struct
import sys
from pathlib import Path

ico, out = Path(sys.argv[1]), Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)
data = ico.read_bytes()
_, _, count = struct.unpack("<HHH", data[:6])
for i in range(count):
    width, _, _, _, _, _, size, offset = struct.unpack("<BBBBHHII", data[6 + 16 * i : 22 + 16 * i])
    png = data[offset : offset + size]
    if png[:4] == b"\x89PNG":
        (out / f"{width or 256}.png").write_bytes(png)
