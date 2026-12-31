# Codec patents

On Windows and macOS OPR uses the H.264 encoder of the operating system (Media Foundation and VideoToolbox),
so the encoder licence is the system vendor's; on Windows it may also use the NVIDIA driver's own encoder (NVENC,
loaded at run time) when the display's chip cannot encode. On Linux OPR uses a hardware encoder (VA-API or NVENC) when
there is one, otherwise the OpenH264 library at run time: the system's copy, or Cisco's binary, which OPR downloads
only when you ask and which Cisco's patent licence covers. The Linux binary contains no H.264 or AAC encoder; it
records sound as Opus through the system's libopus. The Linux AppImages are published from version 0.1.2 on that
basis; no lawyer has reviewed it, so anyone who redistributes a Linux build should take their own advice on H.264
patents. This is not legal advice.

Research behind this: [dev/research/codec-licensing.md](dev/research/codec-licensing.md). The publishing decision: [PUBLISHING.md](PUBLISHING.md).
