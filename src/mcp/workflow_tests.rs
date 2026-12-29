//! Exercise the real draw, readback, Play and output paths together. Run
//! serially with a headless adapter and a local MCP socket.
use super::*;
use crate::app::{Harness, RustudioApp};

fn frame(app: &mut RustudioApp, ctx: &egui::Context) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320., 192.))),
        focused: true,
        ..Default::default()
    };
    let _ = ctx.run_ui(raw, |ui| app.frame(ui));
}

fn call(app: &mut RustudioApp, ctx: &egui::Context, name: &str, args: J) -> ToolResult {
    let result = match app.ed.mcp_call(ctx, name, &args) {
        Step::Done(r) => r,
        Step::Wait(mut op, timeout) => {
            let start = Instant::now();
            loop {
                frame(app, ctx);
                if let Some(result) = app.ed.mcp_poll(&mut op, ctx) {
                    break result;
                }
                assert!(start.elapsed() < timeout, "{name} timed out");
            }
        }
    };
    assert!(!result.is_error, "{name}: {}", result.summary());
    result
}

#[test]
#[ignore = "requires headless GPU and local MCP socket, run serially"]
fn stream_and_compare_two_playtests() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let ctx = egui::Context::default();
            rustudio_engine::ti::install(&ctx);
            let state = crate::offscreen::render_state(&crate::offscreen::wgpu_options(false)).unwrap();
            let mut harness = Harness::test_empty();
            harness.run.no_render = false;
            let mut app = Box::new(RustudioApp::new_in(&ctx, Some(state), None, None, harness, false));
            app.ed.game.fixed_dt = Some(1. / 60.);
            app.ed.game.default_player_scripts = false;
            app.ed.mcp.init(false);
            app.ed.mcp.env_port = Some(settings::DEFAULT_PORT);
            frame(&mut app, &ctx);
            assert!(app.ed.mcp.server.is_some());
            let start = call(&mut app, &ctx, "stream_view", json!({"action":"start","max_edge":240}));
            let id = start.structured.unwrap()["stream_id"].clone();
            let mut previews = Vec::new();
            let mut preview = |app: &mut RustudioApp, mode: &str| {
                let next = call(app, &ctx, "stream_view", json!({"action":"next","stream_id":id}));
                let bytes =
                    rustudio_core::asset_import::decode_base64(next.content[0]["data"].as_str().unwrap()).unwrap();
                let image = image::load_from_memory(&bytes).unwrap();
                let report = next.structured.unwrap();
                assert_eq!(report["frame"]["mode"], mode);
                assert_eq!(report["frame"]["size"], json!([image.width(), image.height()]));
                assert!(image.width() <= 240 && image.height() <= 240);
                if let Some(dir) = std::env::var_os("HEX_MCP_TEST_OUTPUT") {
                    std::fs::write(std::path::Path::new(&dir).join(format!("{mode}.jpg")), bytes).unwrap();
                }
                previews.push(report["frame"].clone());
            };
            preview(&mut app, "edit");
            call(
                &mut app,
                &ctx,
                "create_instance",
                json!({"class":"Script","name":"Probe","parent":"ServerScriptService"}),
            );
            call(&mut app, &ctx, "create_vfx", json!({"kind":"fire","position":[6,5,-5]}));
            for (i, code) in ["error('playtest diagnostic probe')", "print('probe fixed')"]
                .iter()
                .enumerate()
            {
                call(
                    &mut app,
                    &ctx,
                    "set_source",
                    json!({"path":"ServerScriptService.Probe","source":code}),
                );
                call(&mut app, &ctx, "play", json!({}));
                for _ in 0..12 {
                    frame(&mut app, &ctx);
                }
                let action = if i == 0 { "baseline" } else { "report" };
                let report = call(&mut app, &ctx, "playtest_diagnostics", json!({"action":action}))
                    .structured
                    .unwrap();
                assert!(report["after"]["fps"].as_f64().is_some_and(|v| v > 0.), "{report}");
                assert!(report["after"]["p95_frame_ms"].is_number());
                if i == 0 {
                    assert!(
                        report["after"]["errors"].to_string().contains("diagnostic probe"),
                        "{report}"
                    );
                    preview(&mut app, "play");
                    let mut frames = Vec::new();
                    for t in [0, 200] {
                        for (preset, pos) in [("front", [6, 6, -8]), ("right", [9, 6, -5])] {
                            frames.push(json!({"preset":preset, "timestamp_ms":t,
                                "camera_position":pos, "look_at":[6,6,-5]}));
                        }
                    }
                    let visual = call(
                        &mut app,
                        &ctx,
                        "validate_visual",
                        json!({"frames":frames,"width":128,"height":128}),
                    )
                    .structured
                    .unwrap();
                    assert_eq!(visual["clock"], "simulation");
                    let shots = &visual["frames"];
                    assert_eq!(shots[0]["actual_ms"], shots[1]["actual_ms"]);
                    assert_eq!(shots[2]["actual_ms"], shots[3]["actual_ms"]);
                    assert!(shots[2]["actual_ms"].as_f64().unwrap() >= 200.);
                    if let Some(dir) = std::env::var_os("HEX_MCP_TEST_OUTPUT") {
                        std::fs::write(
                            std::path::Path::new(&dir).join("timed.json"),
                            serde_json::to_vec_pretty(&visual).unwrap(),
                        )
                        .unwrap();
                    }
                    for index in 0..2 {
                        let metrics =
                            reference::compare(&shots[index]["signature"], &shots[index + 2]["signature"]).unwrap();
                        assert!(
                            metrics["rgb_mae"].as_f64().unwrap() > 0.,
                            "expected animated mesh in view {index}"
                        );
                    }
                } else {
                    assert!(report["delta"]["output_errors"].as_f64().unwrap() < 0., "{report}");
                    assert!(report["delta"]["fps"].is_number());
                    assert_eq!(report["delta"]["luau_errors_with_location"], -1.);
                    if let Some(dir) = std::env::var_os("HEX_MCP_TEST_OUTPUT") {
                        std::fs::write(
                            std::path::Path::new(&dir).join("diagnostics.json"),
                            serde_json::to_vec_pretty(&report).unwrap(),
                        )
                        .unwrap();
                    }
                }
                call(&mut app, &ctx, "stop", json!({}));
                frame(&mut app, &ctx);
            }
            call(&mut app, &ctx, "stream_view", json!({"action":"stop","stream_id":id}));
            assert_eq!(previews.len(), 2);
        })
        .unwrap()
        .join()
        .unwrap();
}
