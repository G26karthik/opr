# Progress

Resume here. Update after every step.

## State
- Stage A (research, experiments) and the portable core run in parallel.
- Engine contracts, session, timeline, scheduler: written, on main.

## Running work (branches wt/<name>, worktrees in ~/.cache/opr-wt/<name>)
| Branch | Content | State |
|---|---|---|
| wt/mux | hybrid MP4 + recovery | running |
| wt/compose | camera renderer, CPU canvas | running |
| wt/mixer | audio mixer | running |
| wt/winaudio | WASAPI, MF AAC | running |
| main tree | docs/research/*, crates/bench (encoder experiment) | running |

## Next
1. Merge the branches above. 2. Windows video path (WGC, D3D11, Media Foundation) and camera.
3. Application UI. 4. Linux, macOS backends. 5. Benchmarks, recovery tests, hardening, simplification.

## Conventions
- Build outside OneDrive: `CARGO_TARGET_DIR=~/.cache/opr-target/<name>`.
- No push, release or publication without the owner's approval.
