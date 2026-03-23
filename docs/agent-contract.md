# Agent Contract

`pixel` is designed to be called by any external agent over a stable CLI surface.

## Recommended flow

1. `pixel inspect <project.pixel> --json`
2. Build an `OperationBatch` in JSON or DSL.
3. `pixel exec <project.pixel> --ops ops.json --dry-run`
4. Validate `changed_bbox`, `warnings`, and `error`.
5. `pixel exec <project.pixel> --ops ops.json`
6. `pixel render <project.pixel> --output out.png --scale 4`

## Rules

- Always inspect before editing so layer names, dimensions, revision, and palette are current.
- Prefer JSON for model-to-tool calls. Use DSL only when a human-readable text program is useful.
- Treat `pixel exec` as the only write entrypoint. Other commands should be read-only or revision navigation.
- When a project uses a restricted palette, default behavior is rejection. If quantization is desired, set it explicitly per operation or batch.
- `undo` and `redo` move the current revision pointer by replaying the logged operation history.

## JSON request shape

```json
{
  "ops": [
    {
      "op": "fill_rect",
      "rect": { "x": 0, "y": 0, "width": 16, "height": 16 },
      "color": { "r": 255, "g": 0, "b": 0, "a": 255 }
    }
  ],
  "options": {
    "dry_run": false,
    "default_quantization": "reject"
  }
}
```

## JSON response shape

```json
{
  "ok": true,
  "revision": 3,
  "changed_bbox": { "x": 0, "y": 0, "width": 16, "height": 16 },
  "warnings": [],
  "artifacts": [
    "/absolute/path/to/project.pixel/layers"
  ],
  "dry_run": false
}
```

## CLI examples

```bash
pixel init hero.pixel --size 32x32
pixel inspect hero.pixel --json
pixel exec hero.pixel --ops examples/fill-red.json --dry-run
pixel exec hero.pixel --ops examples/fill-red.json
pixel exec hero.pixel --dsl examples/smiley.dsl
pixel render hero.pixel --output hero.png --scale 8
```
