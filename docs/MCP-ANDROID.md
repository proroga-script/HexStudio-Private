# Android MCP visual workflow

Use the existing MCP panel, local authenticated HTTP connection or trusted
relay. The six new tools use ordinary MCP calls, the existing permission
switches and the same confirmation policy. Each example below is a tool's
arguments object. Results include JSON in `structuredContent` and text for
older clients. Never put tokens or private media in a committed test file.

## Live preview in Edit and Play

Enable Read. Call `stream_view` with `{"action":"start"}` and keep the returned
`stream_id`. Repeatedly call `{"action":"next","stream_id":"…"}` to get the
next newly drawn front viewport as an MCP JPEG plus a timestamp, dimensions,
mode and sequence. Use `status` or `stop` with the same ID. Changing between
Edit and Play does not require reconnecting. A hidden viewport can time out
after 10 seconds. A suspended app, revoked Read permission, server shutdown
or 20 seconds without a pull releases the session.

With the endpoint in `MCP_URL` and the access token in `MCP_TOKEN`, a Node 22+
client can pipe the preview to a viewer on a computer.

```sh
STREAM_EDGE=480 STREAM_FPS=6 STREAM_KBPS=1000 node scripts/mcp-stream.mjs | ffplay -f mjpeg -i -
```

The three values above are the default ceilings. The corresponding start
fields are `max_edge` (160–800 pixels), `max_fps` (1–12) and `max_kbps`
(128–4000 decimal kilobits/s). The budget covers base64 image data and
allows a one-second burst. JSON, transport headers and TLS add overhead.
One pull, one GPU readback and one encoder job share a single slot. There
is no queue of old frames. The GPU downsizes before mapping. Adaptive tiers
reduce resolution, JPEG quality and rate when the editor exceeds its frame
budget, a device heats up, encoding takes too long or the client falls behind.
The preview rate is independent of the 60 FPS game target.

## Reference frames and comparison

Enable Places for `analyze_reference`. Provide an absolute path readable by
the app or a base64 data URI. A path is local to the device running HexStudio.
Processing is local. Sending an inline reference through a relay transfers
the input to that relay.

```json
{
  "source": "/absolute/path/on/device/action.mp4",
  "frames": 6,
  "interval_ms": 120,
  "landmarks": {"wrist": [0.38, 0.43], "elbow": [0.31, 0.49]}
}
```

PNG, JPEG, BMP, animated GIF, MP4 and WebM are supported, subject to the
device's installed codecs. Android uses MediaExtractor and MediaCodec with
presentation timestamps, crop and rotation. Its preview converts flexible
8-bit YUV 4:2:0 with a limited-range BT.601 approximation. Desktop video
requires ffmpeg 5.1+. Use a short clip starting at the action of interest.
Limits include 12 MiB of input, 6 megapixel stills, 2,073,600 pixels per
video frame, one active decoder and up to 12 returned frames. The first
timestamp is zero. GIF delays and video presentation timestamps determine
subsequent times. The requested interval is minimum sample spacing.

Each result has ordered PNG previews and a `frames` array. Each frame
contains a compact 32×32 RGBA signature, time in ms, a foreground centroid,
area fraction, principal axis, centroid displacement and velocity when
measurable. For a 2D pose, seed up to 16 named, high-contrast landmarks
on frame zero. Coordinates are fractions of width and height from top
left. Local patch tracking checks forward and backward agreement and returns
null when a point is lost. This does not infer an anatomical skeleton,
3D pose or occluded joints. Flat patches, fast motion, clutter and uniform
backgrounds can make tracking or silhouette measurements unavailable.

Enable Read and call `validate_visual` with the following arguments to
record a render baseline.

```json
{"focus_target":"Workspace.Arch","width":224,"height":224}
```

The defaults capture front, right, top and isometric angles. For a sequence,
set `frames` explicitly. For example, the following captures four actual
renders over two instants.

```json
{
  "focus_target":"Workspace.Arch",
  "frames":[
    {"timestamp_ms":0,"preset":"front"},
    {"timestamp_ms":0,"preset":"right"},
    {"timestamp_ms":300,"preset":"front"},
    {"timestamp_ms":300,"preset":"right"}
  ]
}
```

Pass the returned `frames` back after a change with the same dimensions
and FOV. This reuses the camera poses. To compare an external reference,
pass the `frames` array from `analyze_reference`, assigning each frame
its corresponding `preset` (default front). For exact placement supply
`camera_position` and `look_at` together per frame. Match aspect ratio,
viewpoint and background. Use separate reference images for different views.

Cameras are fitted once at the start. All views at the same timestamp use
the same simulation state. A single batch of up to four readbacks is in
flight. The maximum is 12 frames over 15 seconds, 64–384 pixels per axis.
This offscreen scene pass uses the editor quality manager. UI, overlays
and simulation-only particles can differ from the streamed viewport.
Run timing checks separately from performance measurements because taking
extra views costs GPU time.

Inspect `remaining`, `warnings` and per-frame `issues`. The defaults require
normalized RGB mean absolute error ≤ 0.10, silhouette intersection over
union ≥ 0.70, normalized centroid distance ≤ 0.08 and timing error ≤ 80 ms.
Change these with `max_rgb_mae`, `min_iou`, `max_alignment` and `max_lag_ms`.
The silhouette uses transparency or contrast against side borders. Missing
foreground fails a silhouette or alignment check. A baseline without any
reference signatures returns a null verdict. Timing uses elapsed simulation
time during Play and wall time in Edit. The nearest unique reference pose
in the same view estimates phase shift. Static or tied poses have no phase
estimate. A slow capture reports the actual sample time.

## Procedural effects

Enable Edit. Examples for separate `create_vfx` calls follow.

```json
{"kind":"fire","position":[0,2,0],"layers":3,"turbulence":0.7}
```

```json
{"kind":"vortex","body_part":"RightHand","offset":[0,-0.3,0],"scale":0.6}
```

```json
{"kind":"smoke","attach_to":"Workspace.Chimney.Nozzle","speed":0.7}
```

Choose one of a static position, a Workspace part or attachment, or a local
player limb name. Use the actual limb name for the place's rig. A generated
client Script runs during Play. Static positions get an invisible inert
anchor. Each controller installs in one undo step. The tool allows eight
controllers, each with 2–4 layered shapes. Fixed-topology EditableMeshes
use 30 vertices per layer and 56 triangles for a plume or 60 for a vortex.
Layers deform at up to 30 Hz, reduce to two visible layers at 15 Hz under
load or at distance, and hide beyond 160 studs. Active layers follow the
host between deformations. Missing mesh budget or API support triggers a
warning and animated SpecialMesh primitives. These are layered 3D mesh
approximations of volume, with no fluid solver, ray marching or raycasts.

## Measure PlayTest before and after

With MCP and Read enabled, start Play or Run normally. Diagnostics sample
the drawn viewport, Output and available wgpu allocations automatically.
For a controlled comparison, use the same place, view, device, scene load,
duration, activity and warm-up. Run without extra captures for both windows.

1. After warm-up, call `playtest_diagnostics` with `{"action":"reset"}`.
2. Exercise the scene and call it with `{"action":"baseline"}`. This retains
   the first sample across Stop and starts a new measurement window.
3. Stop, make the edit, replay and repeat the same warm-up and reset.
4. Repeat the scene activity and call it with `{"action":"report"}`.

`before`, `after` and numeric `delta` (after minus before) include mean FPS,
frame time, p95/p99, GPU allocation totals and error counts. Inspect sample
durations and `same_title_and_mode` before drawing conclusions. A frame is a
new viewport draw, not a compositor presentation. Percentiles cover the
last 600 intervals. Means and over-budget counts cover the window. No
intervals gives null FPS. GPU samples every three seconds cover the wgpu
allocator only. Unsupported backends return null. Script errors with a
parsed source location are counted separately from all Output errors.
The report keeps up to 12 examples and flags lost Output lines. Use
`read_output` and `capture_profile` for deeper investigation.

## Bounded build and correction

Use `build_compare_fix` in local Edit. It operates on a copy of the document
using the same building setters and bounds as `batch_mutate`.

```json
{
  "operations":[
    {"op":"create","class":"Part","parent":"Workspace","name":"Beam",
     "properties":{"Position":[0,3,0],"Size":[4,1,1],"Anchored":true}}
  ],
  "checks":[{"path":"Workspace.Beam","center":[0,4,0],"size":[6,1,1],"tolerance":0.01}],
  "max_iterations":2,
  "commit":false
}
```

Review `history`, `remaining` and `stop_reason`. The tool measures individual
world bounding boxes, proposes position and local-size corrections and
rechecks their actual extents. No progress or an exhausted budget discards
the batch. A successful dry run also discards it. Repeat with `commit:true`
to apply a passing build in a single undo step. The existing `undo` and
`redo` tools operate on that step. Each check targets a distinct part of
this batch. Limits are 128 primitive creates or updates, 32 checks and at
most four correction passes. Deletes, scripts, reparenting, Team Create
and active Play are excluded. The repair verdict covers geometry only.
Use `validate_visual` and Play diagnostics for independent appearance and
runtime checks before accepting a build.

## Android verification and signing

Use the existing Android workflow with `arm64-v8a` and `require_release_key`
enabled for upgrades. For local production builds set the existing signing
variables and run `ANDROID_REQUIRE_KEYSTORE=1 tools/android/build-apk.sh --arm64`.
The script can separately produce an aligned signing input with
`--arm64 --unsigned`. This input requires the original signing key before
installation. Compare the certificate reported by `apksigner verify --print-certs`
with the installed build. The application ID is `io.github.rippelz.rustudio`.

On a Moto G 5G, check Edit to Play streaming, rotation, background and resume,
device video decode, and one repeatable performance run after warm-up.
A 60 FPS target corresponds to 16.67 ms per frame. Record thermal conditions,
FPS, p95 and p99, allocator availability and script errors for both windows.
A desktop software adapter can verify functionality but cannot establish
Adreno 619 performance.
