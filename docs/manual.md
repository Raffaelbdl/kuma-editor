# kuma manual

The README covers install and first use. This page holds what `kuma --help`, the JSON schema
(`GET /api/schema`) and the agent's guides do not say.

## How it fits together

```
desktop app ── one daemon per open project
editor UI   ◄─ WS/HTTP ─► kuma daemon ─┬─ kuma-mlt      JSON → MLT XML → melt (render)
agent (MCP) ◄─ stdio ───► (state, undo, ├─ kuma-overlay  HTML → hyperframes → PNG frames with alpha
                           jobs)        └─ engine/       libmlt++: JPEG frames, SDL2 audio clock
```

An overlay is live DOM in the preview of the open sequence, and baked frames everywhere else.

## Files kuma looks for

| What | Where |
|---|---|
| Repository | `--repo`, `KUMA_REPO`, a parent of the working directory or the binary, the project's `.mcp.json` |
| Library (blueprints, presets, design systems, fonts) | `~/.local/share/kuma`, the project's `libraries`, `KUMA_LIBRARY` (`:`-separated); later wins |
| Project's own | `overlays/`, `presets/`, `fonts/`, `design-system/`; these win over a library |
| whisper.cpp | the rebuild's own, `PATH` or `KUMA_WHISPER_BIN`; models in `~/.local/share/kuma/models` or `KUMA_WHISPER_MODEL` |
| Cache | `.kuma/` beside the project; `kuma cache prune` empties what is unused |
| Running daemons | `~/.local/state/kuma/daemons`, listed by `kuma servers` |

`KUMA_BAKE_JOBS` and `KUMA_RENDER_THREADS` set how much runs at once (default: half the
hardware threads, at most 8).

## Editor

- Letters bring a panel to the front: `b` bin, `p` marker at playhead, `m` markers, `h` history,
  `r` render queue, `i` inspector, `t` timeline. **Ctrl+K** runs any command by name.
- The padlock at the foot of the rail lets panels move; *Reset the dock* puts them back.
- `½ · proxies` previews at half size from proxies of heavy footage. `full · originals` reads the
  files themselves. Renders and samples never use a proxy.
- The reload button under the frame rebuilds the preview and says what was baked.
- *Reload from file* on a bin row, or `kuma -p <file> reprobe`, reads a replaced file again.

## Desktop app on Linux

`npm run app:install` adds kuma to the app grid. On Ubuntu 23.10 and later it also prints one
`sudo` command, for the AppArmor profile Electron's sandbox needs.
`npm --prefix app run uninstall-desktop` removes both. The app joins a daemon already serving the
project instead of starting a second, and leaves that one running.

## Troubleshooting

Start with `kuma doctor --project <file>`.

| Symptom | Do |
|---|---|
| Odd errors after a `git pull` | `npm run rebuild` |
| Agent says "Connection closed" | run the command in `.mcp.json` by hand and read stderr |
| "Preview engine unavailable" | `cmake -S engine -B engine/build && cmake --build engine/build -j` |
| No display | install `xvfb` |
| Bake says "timelines did not become ready" | `kuma lint overlays/<name>` |
| Wrong font | `kuma validate` names the family or the characters |
| Blueprint missing | `GET /api/health`: `blueprint_dirs`, `blueprint_errors` |
| `youtube-nvenc` unavailable | it needs a working NVIDIA encoder; the preset's tooltip says why |

## Limits

- The live preview approximates effects on overlays in CSS; `sample_frames` is exact.
- Overlays always draw over video, bake at full frame, and take no transitions.
- A sequence cannot change speed. Render it and place the file.
- No audio ducking and no denoising.
- An exported `.mlt` opens in Kdenlive as a clip, without Kdenlive's own project data.
