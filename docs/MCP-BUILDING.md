# Building and inspecting scenes over MCP

Connect to an open HexStudio editor using its MCP panel. Enable Read for inspection
and Edit for mutations. Live Team Create writes also require Live. Edit tools refuse
to change a running Play session. A vision client can keep its reference image in
context, compare it to the returned PNGs, then adjust the model in studs.

All examples below are JSON arguments for `tools/call`. Use Explorer paths such as
`Workspace.Arch.Beam`, quoted segments such as `Workspace["a.b"]`, or a returned
`#id` to disambiguate same-name siblings. XYZ vectors are three numbers. Rotations
are Roblox XYZ Euler degrees. CFrames are 12 numbers, position followed by a
right-handed orthonormal 3×3 matrix in row order.

## Build

`batch_mutate` and `build_hierarchy` take the same ordered `operations` array.
Paths refer to the staged document after preceding operations. A batch can contain
up to 4096 operations including nested children. A failed operation discards the
entire batch and preserves redo. An edit with changes creates one undo step.

```json
{
  "operations": [
    {
      "op": "create", "class": "Model", "parent": "Workspace", "name": "Arch",
      "properties": {"PrimaryPart": "Workspace.Arch.Left"},
      "children": [
        {"class": "Part", "name": "Left",
         "properties": {"Position": [-2,2,0], "Size": [1,4,2], "Anchored": true, "Color": "#CF422A"}},
        {"class": "Part", "name": "Beam",
         "properties": {"Position": [0,4.5,0], "Size": [2,1,6], "Rotation": [0,90,0], "Anchored": true}}
      ]
    },
    {"op": "clone", "path": "Workspace.Arch.Left", "name": "Right",
     "properties": {"Position": [2,2,0], "Color": [34,93,220]}}
  ]
}
```

| Operation | Arguments |
| --- | --- |
| `create` | `class`, `parent`, optional `name`, `properties`, `children`. A nested child inherits its parent and defaults to create. |
| `update` | `path` and one or more of `name`, `parent`, `properties` |
| `clone` | `path`, optional `parent`, `name`, `properties`. Defaults to the source parent. |
| `reparent` | `path`, `parent`. Part transforms remain in world space. |
| `delete` | `path`, including its descendants |

- Use `Position` and/or `Rotation`, or use `CFrame`. Attachment frames are local.
- Parts support `Size` (0.001–2048 studs per axis), `Material` by enum name,
  `Color`, `Transparency` and `Reflectance` (0–1), and booleans `Anchored`,
  `CanCollide`, `CastShadow`. Part shapes are `Block`, `Ball`, `Cylinder`, `Wedge`,
  and `CornerWedge`. Use a hex color, normalized RGB, or integer RGB bytes when
  any channel exceeds 1. Use hex to distinguish very dark byte colors.
- `Name` and `Parent` inside properties are aliases for the operation fields.
  A model's `PrimaryPart` accepts a descendant BasePart path, including a forward
  reference, or null to clear it.
- `transform_group` takes a Model or Folder `path` and at least one of `scale`
  (positive uniform factor), `rotation`, or `translation`. It applies them in
  that order in world space. `pivot` accepts `"center"` (default AABB center),
  `"model"` (stored or computed Model pivot), or an explicit XYZ point.

Mutations return `created`, `updated`, `deleted`, `bounds`, `warnings`, and `errors`.
Each surviving changed item has its final path and id in `bounds`, with null bounds
for objects without geometry. The original `create_instance`, `clone_instance`,
`move_instance`, `set_properties`, and `delete_instances` tools also provide
structured verification. Use `undo` or `redo` for the document history.

## Inspect and measure

- `inspect_scene` takes optional `path` (defaults to Workspace), `offset` and
  `limit` (200 by default, up to 2000). It includes the root. Follow `next_offset`.
- `inspect_instance` takes a single `path`. Both tools report paths, ids, ClassName,
  parent, child count, world poses and applicable building properties.
- `measure_spatial` takes `a` and `b` paths. `alignment_delta`, `min_delta`, and
  `max_delta` are B minus A. `center_distance` uses the two world AABB centers.
  `axis_gap`, `axis_overlap`, and `penetration` are per-axis AABB separation,
  common interval length, and distance to separate along that axis. `surface_gap`
  is the minimum solid primitive distance over descendant part pairs, zero for
  contact or intersection. Up to one million pairs are accepted.

World bounds use the engine's part transforms and sizes, round balls, X-axis
cylinders and the wedge vertices. Terrain contributes voxel bounds to framing.
Measurements exclude terrain. Custom meshes, unions and trusses use their part
boxes. AABB overlap alone does not prove that two shapes intersect.

## Responsive ScreenGui audit

Call `audit_ui` on each existing ScreenGui below StarterGui after creating or updating a menu/HUD. It runs the native GUI layout for six default device canvases (small Android portrait/landscape, notched phone, Android tablet, 720p and 1080p desktop). It does not change the place or its undo history. Custom dimensions are logical device points, not physical panel resolution. A Moto G or another device can be tested by supplying the actual viewport and safe-area insets.

```json
{"path":"StarterGui.Hud","viewports":[{"device":"samsung_galaxy_a06","orientation":"portrait"},{"width":800,"height":360,"safe_insets":[0,21,47,47],"touch":true},{"device":"hd_720"}]}
```

Use the returned issue paths, sizes and measured rectangles to decide what needs to change. A right-aligned control can use AnchorPoint (1,0.5) plus Position scale X=1 and a negative margin; a centered modal often uses (0.5,0.5) and scale (0.5,0.5). Prefer appropriate sizing/layout/composition and min/max constraints, not blanket conversion of offsets or anchors. Small touch controls and overlapping sibling controls are review suggestions, not definitive failures: intentionally stacked panels, full-screen effects and scrolling may extend outside a canvas.

The audit is bounded (512 instances, 64 depth, six viewports, up to 128 issue details each). It doesn't execute scripts, inspect PlayerGui during Play, validate input behavior or model exact device notches not supplied. Use the actual Device Simulator and Roblox-client checks on target hardware for dynamic GUI states; font metrics may be provisional until the assets load. Run again with matching viewport after adjusting the UI.

## Capture

`capture_viewport` and `capture_multiview` return a base64 MCP `image/png` item
and metadata as both JSON text and `structuredContent`. They render offscreen
using the editor's wgpu scene, lighting and supported MSAA. They require a
rendering device. The editor camera stays in place.

```json
{"focus_target":"Workspace.Arch","width":1024,"height":1024,"show_bounds":true,"show_axes":true}
```

- `focus_target` defaults to `"scene"`. It controls framing, leaving other objects
  visible. Fit uses all eight AABB corners, with about 80% fill. Vertical `fov`
  defaults to 70 degrees (1–120). Both dimensions default to 1024, maximum 2048.
- Single views accept `preset` values `front` (from −Z), `back`, `left`, `right`,
  `top`, `bottom`, `isometric`, and `three_quarter` (default). Use `camera_position`
  instead of a preset to set the exact position. `look_at` defaults to the target
  center. The minimum dimension is 64 pixels.
- The multiview image uses even dimensions of at least 128 pixels for the entire
  sheet. Its `views` array follows row order, FRONT, RIGHT, TOP, ISOMETRIC.
- `hide_gizmos` defaults to true. `show_grid`, `show_axes`, `show_bounds` and
  `wireframe` default to false. Metadata includes width, height, target bounds
  (min, max, center, size), camera position, look-at point, FOV and warnings.
  Check warnings for assets still loading. Editor UI and simulation-driven
  particle effects are outside the inspection pass.

## Lighting

`get_lighting` takes an empty object. `set_lighting` accepts any combination of
`properties`, `Atmosphere`, `Sky` and `lights`. Sky and atmosphere objects update
or create the effect. Null removes it. The renderer gives Atmosphere precedence
over fog. Fog distances must be between 0 and 100,000 studs, with FogEnd at
least 0.1 stud above FogStart. Choose either ClockTime (0–24) or TimeOfDay (HH:MM:SS). Local lights
use the batch operations and require a BasePart or Attachment parent.

```json
{
  "properties": {"ClockTime": 16.5, "Brightness": 2, "Ambient": "#727880",
    "OutdoorAmbient": "#a5abb2", "FogStart": 150, "FogEnd": 900, "FogColor": "#c7daef"},
  "Atmosphere": {"Density": 0.2, "Haze": 1, "Offset": 0},
  "Sky": {"StarCount": 2000},
  "lights": [{"op":"create","class":"SpotLight","parent":"Workspace.Arch.Beam",
    "name":"Downlight","properties":{"Face":"Bottom","Angle":65,"Range":22,"Brightness":3}}]
}
```

PointLight, SpotLight and SurfaceLight support Color, Brightness, Range (0–120),
Shadows and Enabled. SpotLight and SurfaceLight also support Face and Angle (0–180).
The tool schemas list skybox face, sun, moon and atmosphere fields.

## Regression tests

Run `./tools/agent-cargo.sh test --profile agent --locked -p rustudio --lib mcp::`
with a headless wgpu adapter, including software Vulkan. Set `HEX_MCP_TEST_OUTPUT`
to an existing directory to save the decoded examples and `HEX_MCP_TEST_MAX=1` to
also exercise both tools at 2048×2048.
