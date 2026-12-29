use super::*;
use serde_json::json;

fn empty() -> Document {
    let mut d = Document::empty();
    d.ensure_services();
    d
}

fn scene() -> J {
    json!({"operations":[
        {"op":"create","class":"Model","name":"Arch","parent":"Workspace",
         "properties":{"PrimaryPart":"Workspace.Arch.Left"},
         "children":[
             {"class":"Part","name":"Left","properties":{"Position":[-2,2,0],"Size":[1,4,2],"Color":"#cf422a","Anchored":true,"Shape":"Block","Material":"Brick"}},
             {"class":"Part","name":"Right","properties":{"Position":[2,2,0],"Size":[1,4,2],"Color":[34,93,220],"Anchored":true}},
             {"class":"Part","name":"Beam","properties":{"Position":[0,4.5,0],"Size":[2,1,6],"Rotation":[0,90,0],"Color":"#ffbf30","Anchored":true}}
         ]}
    ]})
}

#[test]
fn hierarchy_measure_and_transform() {
    let mut d = empty();
    let n = d.undo_len();
    let j = edit::mutate(&mut d, "build_hierarchy", &scene()).unwrap();
    assert_eq!(j["created"].as_array().unwrap().len(), 4);
    assert_eq!(d.undo_len(), n + 1);
    let inspect = |d: &Document| spatial::inspect(d, &json!({"path":"Workspace.Arch"}), false).unwrap();
    let arch = inspect(&d);
    assert_eq!(arch["PrimaryPart"], "Workspace.Arch.Left");
    assert_eq!(arch["bounds"]["size"], json!([6., 5., 2.]));
    let args = json!({"a":"Workspace.Arch.Left","b":"Workspace.Arch.Right"});
    let m = spatial::measure(&d, &args).unwrap();
    assert_eq!(m["surface_gap"], 3.);
    assert_eq!(m["center_distance"], 4.);
    assert_eq!(m["axis_gap"], json!([3., 0., 0.]));
    let p = spatial::inspect(&d, &json!({"path":"Workspace.Arch.Left"}), false).unwrap();
    assert_eq!(p["Color"], json!([207, 66, 42]));
    assert_eq!(p["Material"], "Brick");
    edit::mutate(
        &mut d,
        "transform_group",
        &json!({"path":"Workspace.Arch","translation":[10,0,-3],"rotation":[0,90,0],"scale":2}),
    )
    .unwrap();
    assert_eq!(inspect(&d)["bounds"]["center"], json!([10., 2.5, -3.]));
    assert_eq!(inspect(&d)["bounds"]["size"], json!([4., 10., 12.]));
    d.undo().unwrap();
    assert_eq!(inspect(&d), arch);
    d.undo().unwrap();
    assert!(tree::resolve(&d, "Workspace.Arch").is_err());
    d.redo().unwrap();
    assert_eq!(inspect(&d), arch);
}

#[test]
fn rollback_keeps_history_and_redo() {
    let mut d = empty();
    edit::mutate(&mut d, "batch_mutate", &scene()).unwrap();
    d.undo().unwrap();
    let mark = (d.revision, d.undo_len(), d.can_redo().map(str::to_owned));
    for p in [
        json!({"Size":[1,0,2]}),
        json!({"Position":[1e11,1,2]}),
        json!({"Color":"#ごご"}),
        json!({"Anchored":1}),
        json!({"CFrame":[1,2,3,0,0,0,0,0,0,0,0,0]}),
        json!({"Position":[0,1,2,3]}),
        json!({"Shape":"Cube"}),
        json!({"Material":{"String":"Glass"}}),
        json!({"Transparency":1.1}),
    ] {
        let mut args = scene();
        args["operations"][0]["children"][2]["properties"] = p;
        let err = edit::mutate(&mut d, "batch_mutate", &args).unwrap_err();
        assert!(err.contains("children[2]"), "{err}");
        assert_eq!(mark, (d.revision, d.undo_len(), d.can_redo().map(str::to_owned)));
        assert!(tree::resolve(&d, "Workspace.Arch").is_err());
    }
    d.redo().unwrap();
    let before = spatial::inspect(&d, &json!({}), true).unwrap();
    assert!(edit::mutate(
        &mut d,
        "batch_mutate",
        &json!({"operations":[
            {"op":"delete","path":"Workspace.Arch.Left"},
            {"op":"reparent","path":"Workspace.Arch","parent":"Workspace.Arch.Beam"}
        ]})
    )
    .is_err());
    assert_eq!(before, spatial::inspect(&d, &json!({}), true).unwrap());
}

#[test]
fn lighting_and_local_lights() {
    let mut d = empty();
    edit::mutate(&mut d, "batch_mutate", &scene()).unwrap();
    edit::mutate(&mut d,"set_lighting",&json!({
        "properties":{"TimeOfDay":"15:30:00","Ambient":"#ff8800","OutdoorAmbient":[0.5,0.5,0.5],"FogEnd":450,"Brightness":2},
        "Sky":{"StarCount":200,"SkyboxFt":"rbxassetid://1234"},
        "Atmosphere":{"Density":0.25,"Decay":"#112233"},
        "lights":[{"op":"create","parent":"Workspace.Arch.Left","class":"SpotLight","properties":{"Color":"#ff0000","Face":"Front","Angle":60,"Range":30}}]
    })).unwrap();
    let j = properties::lighting(&d).unwrap();
    assert_eq!(j["ClockTime"], 15.5);
    assert_eq!(j["Atmosphere"]["Density"], 0.25);
    assert_eq!(j["Sky"]["StarCount"], 200);
    assert_eq!(j["lights"][0]["Angle"], 60.);
    let path = j["lights"][0]["path"].clone();
    edit::mutate(&mut d,"set_lighting",&json!({"properties":{"ClockTime":18.5},"Atmosphere":null,"lights":[{"op":"update","path":path,"properties":{"Enabled":false}}]})).unwrap();
    let k = properties::lighting(&d).unwrap();
    assert_eq!(k["TimeOfDay"], "18:30:00");
    assert!(k["Atmosphere"].is_null());
    assert_eq!(k["lights"][0]["Enabled"], false);
    d.undo().unwrap();
    assert_eq!(properties::lighting(&d).unwrap(), j);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn offscreen_build_and_capture() {
    // The editor plus a GPU pipeline compiler needs more than libtest's
    // default stack on some drivers.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            use crate::{
                app::{Harness, RustudioApp},
                mcp::server,
                offscreen,
            };
            let ctx = egui::Context::default();
            let state = offscreen::render_state(&offscreen::wgpu_options(false)).expect("headless wgpu device");
            let mut app = RustudioApp::new_in(&ctx, Some(state), None, None, Harness::test_empty(), false);
            app.ed.set_document(empty());
            let original = app.ed.game.cam.pos;
            let mut call = |name: &str, args: J| {
                let request =
                    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}});
                let response = server::handle_message(&request, &json!({}), &mut |name, args| {
                    let ed = &mut app.ed;
                    match ed.mcp_call(&ctx, name, &args) {
                        Step::Done(r) => r,
                        Step::Wait(mut op, timeout) => {
                            let start = std::time::Instant::now();
                            loop {
                                ed.game.poll_assets();
                                if let Some(r) = ed.mcp_poll(&mut op, &ctx) {
                                    break r;
                                }
                                assert!(start.elapsed() < timeout, "{name} timed out");
                                std::thread::sleep(std::time::Duration::from_millis(5));
                            }
                        }
                    }
                })
                .response
                .unwrap();
                let result = &response["result"];
                assert_eq!(result["isError"], false, "{name}: {}", result["content"][0]["text"]);
                result.clone()
            };
            let edits = call("batch_mutate", scene());
            assert_eq!(
                edits["structuredContent"]["bounds"][0]["bounds"]["min"],
                json!([-3., 0., -1.])
            );
            for (name, args) in [
                (
                    "capture_viewport",
                    json!({"focus_target":"Workspace.Arch","preset":"front","width":512,"height":384}),
                ),
                ("capture_multiview", json!({"focus_target":"Workspace.Arch"})),
            ] {
                let result = call(name, args);
                let meta = &result["structuredContent"];
                assert_eq!(meta["target_bounds"]["size"], json!([6., 5., 2.]));
                assert_eq!(meta["target_bounds"]["center"], json!([0., 2.5, 0.]));
                let image = &result["content"][0];
                assert_eq!(image["mimeType"], "image/png");
                let bytes = rustudio_core::asset_import::decode_base64(image["data"].as_str().unwrap()).unwrap();
                assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                if let Some(dir) = std::env::var_os("HEX_MCP_TEST_OUTPUT") {
                    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), &bytes).unwrap();
                }
                let img = image::load_from_memory(&bytes).unwrap().to_rgb8();
                let multi = name == "capture_multiview";
                let (w, h) = if multi { (1024, 1024) } else { (512, 384) };
                assert_eq!(img.dimensions(), (w, h));
                assert_eq!(meta["width"], w);
                assert_eq!(meta["height"], h);
                if multi {
                    for (i, label) in ["front", "right", "top", "isometric"].iter().enumerate() {
                        assert_eq!(meta["views"][i]["preset"], *label);
                    }
                } else {
                    assert_eq!(meta["look_at"], json!([0., 2.5, 0.]));
                    assert!(meta["camera_position"][2].as_f64().unwrap() < -1.);
                }
                let n = if multi { 2 } else { 1 };
                for row in 0..n {
                    for col in 0..n {
                        let tile = image::imageops::crop_imm(&img, col * w / n, row * h / n, w / n, h / n);
                        let colored = tile
                            .to_image()
                            .pixels()
                            .filter(|p| p[0] as i32 - p[2] as i32 > 40)
                            .count();
                        assert!(
                            colored > 500,
                            "{name} tile {col},{row} missing warm colored parts: {colored}"
                        );
                    }
                }
            }
            let overlay = call(
                "capture_viewport",
                json!({
                    "camera_position":[6,7,-9],"look_at":[0,2.5,0],"fov":46,
                    "show_axes":true,"show_bounds":true,"show_grid":true,"hide_gizmos":false,
                    "width":640,"height":480
                }),
            );
            assert_eq!(overlay["structuredContent"]["camera_position"], json!([6., 7., -9.]));
            let pixels =
                rustudio_core::asset_import::decode_base64(overlay["content"][0]["data"].as_str().unwrap()).unwrap();
            if let Some(dir) = std::env::var_os("HEX_MCP_TEST_OUTPUT") {
                std::fs::write(std::path::Path::new(&dir).join("capture_overlays.png"), &pixels).unwrap();
            }
            let img = image::load_from_memory(&pixels).unwrap().to_rgb8();
            assert!(img.pixels().filter(|c| c.0 == [255, 204, 48]).count() > 250);
            for color in [[255, 99, 96], [111, 235, 123], [78, 169, 255]] {
                assert!(img.pixels().any(|p| p.0 == color));
            }
            let clean = call(
                "capture_viewport",
                json!({"camera_position":[6,7,-9],"look_at":[0,2.5,0],"fov":46,"width":640,"height":480}),
            );
            let bytes =
                rustudio_core::asset_import::decode_base64(clean["content"][0]["data"].as_str().unwrap()).unwrap();
            let plain = image::load_from_memory(&bytes).unwrap().to_rgb8();
            // Sample foreground away from the horizon, the bounds and the axes.
            // MSAA lines crossing the eye plane used to cover this area with triangles.
            let changed = img
                .enumerate_pixels()
                .filter(|&(x, y, _)| x >= 490 && y >= 160)
                .filter(|&(x, y, c)| c.0.iter().zip(plain.get_pixel(x, y).0).any(|(a, b)| a.abs_diff(b) > 10))
                .count();
            assert!((100..5000).contains(&changed), "overlay coverage: {changed}");
            if std::env::var_os("HEX_MCP_TEST_MAX").is_some() {
                for tool in ["capture_viewport", "capture_multiview"] {
                    let result = call(tool, json!({"width":2048,"height":2048,"wireframe":true}));
                    let bytes =
                        rustudio_core::asset_import::decode_base64(result["content"][0]["data"].as_str().unwrap())
                            .unwrap();
                    let img = image::load_from_memory(&bytes).unwrap();
                    assert_eq!((img.width(), img.height()), (2048, 2048));
                    if let Some(dir) = std::env::var_os("HEX_MCP_TEST_OUTPUT") {
                        std::fs::write(std::path::Path::new(&dir).join(format!("{tool}_max.png")), &bytes).unwrap();
                    }
                }
            }
            // Reuse the first camera poses to avoid silently refitting a
            // changed scene. A missing beam must be visible in the metrics.
            let baseline = call("validate_visual", json!({"focus_target":"Workspace.Arch"}));
            let frames = &baseline["structuredContent"]["frames"];
            assert_eq!(frames.as_array().unwrap().len(), 4);
            assert!(baseline["structuredContent"]["passed"].is_null());
            let args = json!({"frames":frames,"max_rgb_mae":0.01});
            let same = call("validate_visual", args.clone());
            assert_eq!(same["structuredContent"]["compared"], 4);
            for view in same["structuredContent"]["frames"].as_array().unwrap() {
                assert!(view["metrics"]["rgb_mae"].as_f64().unwrap() < 0.01);
                assert!(view["metrics"]["silhouette_iou"].as_f64().unwrap() > 0.9);
            }
            // The next request must observe deletions even if there has been no
            // on-screen redraw. Verify the image and the reported bounds.
            let removed = call("delete_instances", json!({"paths":["Workspace.Arch.Beam"]}));
            assert_eq!(removed["structuredContent"]["deleted"], json!(["Workspace.Arch.Beam"]));
            let changed = call("validate_visual", args);
            assert_eq!(changed["structuredContent"]["passed"], false);
            assert!(!changed["structuredContent"]["remaining"].as_array().unwrap().is_empty());
            let next = call("capture_viewport", json!({"preset":"front"}));
            let meta = &next["structuredContent"];
            assert_eq!(meta["target_bounds"]["max"], json!([2.5, 4., 1.]));
            assert_eq!(meta["width"], 1024);
            assert_eq!(meta["height"], 1024);
            let bytes =
                rustudio_core::asset_import::decode_base64(next["content"][0]["data"].as_str().unwrap()).unwrap();
            let img = image::load_from_memory(&bytes).unwrap().to_rgb8();
            let middle = image::imageops::crop_imm(&img, 490, 0, 44, 1024);
            assert!(
                middle.to_image().pixels().all(|p| p[0] <= p[2]),
                "stale geometry still rendered between the columns"
            );
            call("undo", json!({}));
            let restored = call("inspect_instance", json!({"path":"Workspace.Arch"}));
            assert_eq!(restored["structuredContent"]["bounds"]["size"], json!([6., 5., 2.]));
            assert_eq!(app.ed.game.cam.pos, original);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn cloned_links_reparent_and_delete_undo_together() {
    let mut d = empty();
    edit::mutate(&mut d, "build_hierarchy", &scene()).unwrap();
    let n = d.undo_len();
    let result=edit::mutate(&mut d,"batch_mutate",&json!({"operations":[
        {"op":"create","class":"Folder","name":"Group","parent":"Workspace"},
        {"op":"clone","path":"Workspace.Arch","name":"Copy","parent":"Workspace.Group"},
        {"op":"reparent","path":"Workspace.Arch.Left","parent":"Workspace.Group"},
        {"op":"update","path":"Workspace.Group.Left","properties":{"Name":"Round","Shape":"Ball","Size":[2,4,2],"CFrame":[2,1,4,1,0,0,0,1,0,0,0,1]}},
        {"op":"delete","path":"Workspace.Arch.Beam"}
    ]})).unwrap();
    assert_eq!(d.undo_len(), n + 1);
    assert_eq!(result["deleted"], json!(["Workspace.Arch.Beam"]));
    assert_eq!(result["warnings"].as_array().unwrap().len(), 1);
    let inspect = |d: &Document, path: &str| spatial::inspect(d, &json!({"path":path}), false).unwrap();
    assert!(inspect(&d, "Workspace.Arch")["PrimaryPart"].is_null());
    assert_eq!(
        inspect(&d, "Workspace.Group.Copy")["PrimaryPart"],
        "Workspace.Group.Copy.Left"
    );
    let sphere = inspect(&d, "Workspace.Group.Round");
    assert_eq!(sphere["bounds"]["size"], json!([2., 2., 2.]));
    assert_eq!(sphere["Position"], json!([2., 1., 4.]));
    d.undo().unwrap();
    assert_eq!(inspect(&d, "Workspace.Arch")["PrimaryPart"], "Workspace.Arch.Left");
    assert!(tree::resolve(&d, "Workspace.Group").is_err());
    assert!(tree::resolve(&d, "Workspace.Arch.Beam").is_ok());
    d.redo().unwrap();
    assert_eq!(inspect(&d, "Workspace.Group.Round"), sphere);
}

#[test]
fn more_edits_than_history_slots_still_undo_once() {
    let mut d = empty();
    let ops: Vec<_> = (0..=rustudio_core::mech::UNDO_LIMIT)
        .map(|i| {
            json!({
                "op":"create","class":"Part","name":format!("Part{i}"),"parent":"Workspace"
            })
        })
        .collect();
    let len = d.dom.len();
    edit::mutate(&mut d, "batch_mutate", &json!({"operations":ops})).unwrap();
    assert_eq!(d.dom.len(), len + ops.len());
    d.undo().unwrap();
    assert_eq!(d.dom.len(), len);
}

#[test]
fn rotated_shapes_and_tiny_clearances() {
    let mut d = empty();
    edit::mutate(&mut d,"batch_mutate",&json!({"operations":[
        {"op":"create","parent":"Workspace","class":"Part","name":"A","properties":{"Size":[2,2,2],"Shape":"Ball","Position":[0,0,0]}},
        {"op":"create","parent":"Workspace","class":"Part","name":"B","properties":{"Size":[2,2,2],"Shape":"Ball","Position":[1.5,1.5,0]}},
        {"op":"create","parent":"Workspace","class":"Part","name":"C","properties":{"Size":[4,2,2],"Shape":"Cylinder","Rotation":[0,0,90]}},
        {"op":"create","parent":"Workspace","class":"Part","name":"W","properties":{"Shape":"Wedge","Size":[2,2,2],"Rotation":[45,0,0]}},
        {"op":"create","parent":"Workspace","class":"Part","name":"K","properties":{"Shape":"CornerWedge","Size":[2,2,2],"Rotation":[0,0,45]}}
    ]})).unwrap();
    let measure = |d: &Document| spatial::measure(d, &json!({"a":"Workspace.A","b":"Workspace.B"})).unwrap();
    let j = measure(&d);
    assert_eq!(j["penetration"], json!([0.5, 0.5, 2.]));
    assert!((j["surface_gap"].as_f64().unwrap() - (4.5f64.sqrt() - 2.)).abs() < 1e-5);
    let size = |path: &str| spatial::inspect(&d, &json!({"path":path}), false).unwrap()["bounds"]["size"].clone();
    assert_eq!(size("Workspace.C"), json!([2., 4., 2.]));
    assert!((size("Workspace.W")[1].as_f64().unwrap() - 2f64.sqrt()).abs() < 1e-5);
    assert!((size("Workspace.K")[0].as_f64().unwrap() - 2f64.sqrt()).abs() < 1e-5);
    edit::mutate(
        &mut d,
        "batch_mutate",
        &json!({"operations":[
            {"op":"update","path":"Workspace.A","properties":{"Shape":"Block"}},
            {"op":"update","path":"Workspace.B","properties":{"Shape":"Block","Position":[2.0000005,0,0]}}
        ]}),
    )
    .unwrap();
    let gap = measure(&d)["surface_gap"].as_f64().unwrap();
    assert!(gap > 0. && gap < 1e-6);
}

#[test]
fn malformed_paths_and_invalid_group_edits_leave_scene_unchanged() {
    let mut d = empty();
    edit::mutate(&mut d, "batch_mutate", &scene()).unwrap();
    let before = spatial::inspect(&d, &json!({}), true).unwrap();
    let mark = (d.revision, d.undo_len());
    for path in [
        r#"Workspace["Arch"]Left"#,
        "Workspace.Arch.Left.",
        "#bad-id",
        "Workspace..Arch",
    ] {
        let args = json!({"operations":[{"op":"delete","path":path}]});
        assert!(edit::mutate(&mut d, "batch_mutate", &args)
            .unwrap_err()
            .contains("operations[0].path"));
    }
    for scale in [0., -2., 0.00001, 400.] {
        let args = json!({"path":"Workspace.Arch", "scale":scale});
        assert!(edit::mutate(&mut d, "transform_group", &args)
            .unwrap_err()
            .contains("scale"));
    }
    assert_eq!(mark, (d.revision, d.undo_len()));
    assert_eq!(before, spatial::inspect(&d, &json!({}), true).unwrap());
}

#[test]
fn light_changes_and_environment_roll_back_together() {
    let mut d = empty();
    edit::mutate(&mut d, "build_hierarchy", &scene()).unwrap();
    let setup = json!({"lights":[
        {"op":"create","class":"PointLight","parent":"Workspace.Arch.Left","properties":{"Range":12,"Shadows":true}},
        {"op":"create","class":"SurfaceLight","parent":"Workspace.Arch.Right","properties":{"Angle":45,"Face":"Right","Enabled":false}}
    ]});
    let report = edit::mutate(&mut d, "set_lighting", &setup).unwrap();
    let lights = &report["lighting"]["lights"];
    assert_eq!(lights.as_array().unwrap().len(), 2);
    assert!(lights
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["Face"] == "Right" && l["Angle"] == 45.));
    let before = properties::lighting(&d).unwrap();
    let mark = (d.revision, d.undo_len());
    for args in [
        json!({"Sky":{},"properties":{"Brightness":4},"lights":[
            {"op":"delete","path":"Workspace.Arch.Left.PointLight"},
            {"op":"update","path":"Workspace.Arch.Right.SurfaceLight","properties":{"Angle":190}}
        ]}),
        json!({"properties":{"ClockTime":3,"TimeOfDay":"12:00:00"}}),
        json!({"properties":{"FogStart":200,"FogEnd":50}}),
        json!({"lights":[{"op":"create","class":"SpotLight","parent":"Workspace"}]}),
    ] {
        assert!(edit::mutate(&mut d, "set_lighting", &args).is_err());
        assert_eq!(mark, (d.revision, d.undo_len()));
        assert_eq!(properties::lighting(&d).unwrap(), before);
    }
}
