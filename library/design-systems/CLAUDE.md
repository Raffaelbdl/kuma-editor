# Writing a design system

A document an agent reads, never code kuma loads. `kuma design-system <id>` copies it to
`<project>/design-system/`; applying it is an ordinary edit to an overlay or its vars.

```
design-systems/<id>/
  DESIGN.md     its first `# heading` is the name shown
  tokens.css    the same values as `:root { --ds-… }`, to copy into an overlay
```

In `DESIGN.md`, give numbers for:
- **Use**: the footage it suits, and where it does not belong.
- **Colour**: a table of roles, values and where each is used. Usually one accent.
- **Type**: an offline stack; size, weight and tracking per role. Nothing under about `1.6u`.
- **Geometry**: radius, padding, strokes, gaps.
- **Motion**: entrance, exit and stagger, with exits anchored to the clip's length.
- **Legibility**: safe margins, when a scrim is needed, how long a line stays.
- **In kuma**: which vars carry which value.

Lengths are in `--u` (`1vh × size`), never `px`, so both orientations work. No markup or layouts.
