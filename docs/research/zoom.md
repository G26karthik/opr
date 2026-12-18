# Click zoom: baked in or metadata

Where the detail comes from (code, checked 2026-12): only the Windows GPU path zooms. `Composer::crop` cuts the view from the native WGC surface and the `scale` shader samples it once into the output size, so a 2x zoom of a 4K capture recorded at 1080 lines is 1:1 native pixels. The CPU, Linux and macOS paths do not zoom (`VideoPath::set_view` returns false). Test: `a_zoomed_view_keeps_the_detail_of_the_capture` (WARP).

Zoom as metadata (record the whole screen at native size, zoom in post) was investigated, not built. Reasoning, not measurements:

- For: the zoom is editable and undoable after the fact, and the unzoomed parts keep the detail too if the output stays native.
- Against: the file holds 4x the pixels of a 1080 recording on a 4K screen (encoder cost, size and the 4K frame rate limits of hardware encoders all go up), to show the zoomed region at 1080 lines which baked zoom already does.
- Against: no player honours a dynamic crop in MP4; a viewer needs an OPR player or an export that re-encodes (a second generation, and export time).
- A sidecar already exists (`.pointer.csv` keeps unzoomed positions), so the data for a later editor is there; the missing part is the editor and exporter, which is the largest item on the competitor list.
- Verdict: keep zoom baked in. Revisit when an editor exists.
