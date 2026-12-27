# kuma-editor

A video editor you share with an AI agent. You cut footage on a timeline; titles and animations
are small web pages on top of it; your coding agent works in the same project over MCP and looks
at the rendered frames. Every edit is live and can be undone.

![You ask, the agent builds, the agent looks, you decide](docs/media/kuma-loop.gif)

- ▶ **[How the editor works](https://youtu.be/MIhg9J0PoT4)**
- ▶ **[Something made with it](https://youtu.be/t06FCkF8cQY)** (a remake of [this video](https://youtu.be/ubD6C20NhGk))

> **Status: proof of concept.** Linux only, built for one person's workflow.

## Install

Needs Linux, [Rust](https://rustup.rs/) and Node.js 22+.

```sh
sudo apt install ffmpeg melt libmlt-dev libmlt++-dev libsdl2-dev libturbojpeg0-dev cmake xvfb
git clone https://github.com/Raffaelbdl/kuma-editor.git
cd kuma-editor
npm run rebuild      # builds everything, then runs `kuma doctor`; run it again after every pull
kuma library         # installs the starter overlays, presets and fonts
```

## Use

```sh
npm run app          # the desktop app
kuma serve           # or, in a project folder, the same editor at http://127.0.0.1:7455
```

A project is a folder with a `<name>.kuma.json` and your media. Renders land in `renders/`.

![The editor: bin, preview, inspector and timeline](docs/media/kuma-editor.gif)

**With an agent:** every project has an `.mcp.json` and a `kuma-video` skill. Start your agent in
the folder (Claude Code: `claude`), approve the `kuma` server and ask: *"cut the silences"*,
*"add a title that says Day 1"*. `kuma mcp-config` adds both to an older project.

![The agent's tools](docs/media/kuma-tools.gif)
![An edit is one JSON Patch, and it can be undone](docs/media/kuma-patch.gif)
![Two editors, one file: stale edits are refused](docs/media/kuma-revision.gif)

**Overlays** are folders with an `index.html` and an `overlay.json`. `kuma new-overlay my-thing`
writes one, `kuma lint overlays/my-thing` checks it, and
[the contract](library/blueprints/CLAUDE.md) says what it must do.

![Every mark here is an overlay: a small web page, baked frame by frame](docs/media/kuma-overlays.gif)

`kuma --help` lists the commands. The [manual](docs/manual.md) has paths, troubleshooting and limits.

## Licence

[MIT](LICENSE). kuma runs [MLT](https://www.mltframework.org/) (LGPL), ffmpeg and melt as separate
programs, links MLT in the preview engine, and uses
[hyperframes](https://github.com/heygen-com/hyperframes) (Apache-2.0),
[whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT) and GSAP (its own licence).
