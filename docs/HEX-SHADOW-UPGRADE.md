# HexStudio: Shadow Protocol quality pass

Changes are proposed against main 0766268db54fce4a62fc962f7b39b47019d30ab6. They preserve existing Android package IDs, JNI method signatures, relay protocol, user projects, workflows and default model selection.

## What is implemented

- **Reference-driven AI:** existing BYOK providers gain opt-in Smart reasoning (supported model families only), using deeper reasoning for visual references and less for routine reads. Plan mode stays read-only. Prompt asks the agent to compare evidence, inspect UI and verify visual changes. Hosted Roblox Assistant uses an improved vision description prompt; its model limits remain unchanged.
- **Android video references:** select a local compatible MP4/MOV/M4V/WebM via Assistant Attach Photo or File. The existing SAF worker samples six approximate timestamps locally, sends one labeled JPEG contact sheet through the existing image pipeline, and removes the generated cache file after reading. The clip/audio is not sent as full video; motion between samples, exact timings and audio are unverified. Under ten minutes; decoder compatibility varies. Four attachments per message.
- **Responsive HUD:** read-only `audit_ui` tool for one existing ScreenGui, measuring native layout across six default device canvases or custom logical points and safe insets. Reports overflow, text fit, small targets and possible overlaps; does not rewrite anchors or run Lua.
- **Editor UI:** approved Hex pet atlas in the Assistant header, using one half-resolution texture and bounded animation; original cosmic launcher shading with motion and sound settings, and a nonblocking, debounced MCP ready notification on real transport-ready edge.
- **Large scenes:** static-cell scheduling indexes only pending/compaction candidate cells and selects at most available nearest worker slots. No render quality reduction. Initial all-dirty scenes still need traversal and building; renderer/physics/DOM memory remain finite.

## Verification status

On a source-only cloud computer, exact source hashes and patch application were validated and the scheduler differential model passed 125 comparisons over 1,000 mutations. The new Rust regression tests are included. The available computer could not compile Rust or Android Java, so CI, a signed arm64 APK and device playtesting are the next gates; no 60 FPS or fidelity percentage is promised.

## Android test plan

1. Install a matching-signed test APK on a separate test copy. Verify existing projects and default relay settings still work. Do not uninstall a working editor solely to bypass signing.
2. AI attachment: select one short portrait and landscape MP4 and one image; verify six labeled keyframe samples, filename and clear no-audio disclosure. Test corrupt/unsupported video and a 10+ min clip; ensure no UI freeze and normal file/Roblox place picker unchanged.
3. In BYOK on supported model choose Smart. Check text, photo, sampled video, routine tool read and screenshot verification; compare actual usage with manual choices. Unknown provider should fall back to default; hosted Astra quota unchanged.
4. Run `audit_ui` on a fresh HUD with intentionally clipped fixed offsets; test corrected anchor/scale and compare against actual Device Simulator and real Roblox client (portrait, landscape, notched and desktop). Do not auto-rewrite an existing ScreenGui.
5. Toggle reduced motion and sound, test narrow header, Android background/foreground, failed MCP connection and reconnect. Ready sound should fire only on a genuine ready transition; app-wide mute must suppress it.
6. Benchmark settled clean and widely scattered dirty scenes with identical camera, resolution and device settings. Measure median and p95/p99 frame time, CPU/GPU and RSS; increase part count gradually, preserving baseline copy. Stop on thermal/memory pressure. Millions of independent interactive parts at 60 FPS on a 4–6 GB phone are not guaranteed.

No publishing, place mutation or merging is required for this branch.
