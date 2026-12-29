//! Shared JSON schemas for the building tools.
use serde_json::{json, Value as J};

pub(crate) fn properties(tool: &str) -> J {
    let path = json!({"type":"string","minLength":1,"description":"Full instance path or #id"});
    let xyz = json!({"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3});
    let boolean = json!({"type":"boolean"});
    match tool {
        "validate_visual" => {
            let edge = json!({"type":"integer","minimum":64,"maximum":384,"default":224});
            let preset = properties("capture_viewport")["preset"].clone();
            let mut preset = preset;
            preset["default"] = json!("front");
            return json!({
                "focus_target":path, "width":edge, "height":edge, "fov":{"type":"number","minimum":1,"maximum":120},
                "frames":{"type":"array","minItems":1,"maxItems":12,"description":"Ordered by timestamp_ms, up to four angles per instant. Supply frames from analyze_reference or an earlier validation. Use the same dimensions and FOV.",
                    "items":{"type":"object","properties":{"timestamp_ms":{"type":"number","minimum":0,"maximum":15000},
                        "preset":preset,"camera_position":xyz,"look_at":xyz,"signature":{"type":"string"}}}},
                "max_rgb_mae":{"type":"number","minimum":0,"maximum":1,"default":0.1},
                "min_iou":{"type":"number","minimum":0,"maximum":1,"default":0.7},
                "max_alignment":{"type":"number","minimum":0,"maximum":2,"default":0.08},
                "max_lag_ms":{"type":"number","minimum":0,"maximum":15000,"default":80}
            });
        }
        "build_compare_fix" => {
            let mut ops = properties("batch_mutate")["operations"].clone();
            ops["maxItems"] = json!(128);
            let keys = ops["items"]["properties"].as_object_mut().unwrap();
            keys.remove("children");
            keys.insert("op".into(),json!({"enum":["create","update"]}));
            keys.insert("class".into(),json!({"enum":["Part","WedgePart","CornerWedgePart"]}));
            return json!({"operations":ops,
                "checks":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"object","required":["path"],
                    "properties":{"path":path,"center":xyz,"size":xyz,"tolerance":{"type":"number","minimum":0,"maximum":1,"default":0.01}}}},
                "commit":{"type":"boolean","default":false},
                "max_iterations":{"type":"integer","minimum":0,"maximum":4,"default":2}});
        }
        "inspect_instance" => return json!({"path":path}),
        "get_lighting" => return json!({}),
        "measure_spatial" => return json!({"a":path,"b":path}),
        "capture_viewport" | "capture_multiview" => {
            let multi = tool == "capture_multiview";
            let dim = json!({"type":"integer","minimum":if multi{128}else{64},"maximum":2048,"multipleOf":if multi{2}else{1},"default":1024});
            let mut p = json!({"width":dim,"height":dim,
                "focus_target":{"type":"string","default":"scene","description":"Workspace path, #id or scene"},
                "fov":{"type":"number","minimum":1,"maximum":120,"default":rustudio_core::mech::FOV_DEG},
                "hide_gizmos":{"type":"boolean","default":true},"show_grid":boolean,"show_axes":boolean,"show_bounds":boolean,"wireframe":boolean});
            if !multi {
                p["preset"] = json!({"enum":["front","back","left","right","top","bottom","isometric","three_quarter"],"default":"three_quarter"});
                p["camera_position"] = xyz.clone();
                p["look_at"] = xyz;
            }
            return p;
        }
        "inspect_scene" => {
            return json!({"path":path,"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":2000,"default":200}})
        }
        "transform_group" => {
            return json!({"path":path,"translation":xyz,"rotation":xyz,"scale":{"type":"number","exclusiveMinimum":0},
            "pivot":{"oneOf":[xyz,{"enum":["center","model"]}],"default":"center"}})
        }
        _ => {}
    }
    let color = json!({"oneOf":[{"type":"string","pattern":"^#?[0-9a-fA-F]{6}$"},xyz],
        "description":"#RRGGBB, normalized [r,g,b] or RGB bytes if any component exceeds 1"});
    let unit = json!({"type":"number","minimum":0,"maximum":1});
    let positive = json!({"type":"number","minimum":0});
    let mut props = json!({
        "Name":{"type":"string","minLength":1},"Parent":path,"Color":color,"Brightness":positive,"Shadows":boolean,"Enabled":boolean,
        "Range":{"type":"number","minimum":0,"maximum":120},"Angle":{"type":"number","minimum":0,"maximum":180},
        "Face":{"enum":["Front","Back","Top","Bottom","Left","Right"]}
    });
    let atmosphere = json!({
        "Density":unit,"Offset":{"type":"number","minimum":-1,"maximum":1},"Color":color,"Decay":color,
        "Haze":{"type":"number","minimum":0,"maximum":10},"Glare":{"type":"number","minimum":0,"maximum":10}
    });
    let mut sky = json!({
        "SkyboxOrientation":xyz,"CelestialBodiesShown":boolean,
        "SunAngularSize":positive,"MoonAngularSize":positive,"StarCount":{"type":"integer","minimum":0}
    });
    for key in [
        "SkyboxBk",
        "SkyboxDn",
        "SkyboxFt",
        "SkyboxLf",
        "SkyboxRt",
        "SkyboxUp",
        "SunTextureId",
        "MoonTextureId",
    ] {
        sky[key] = json!({"type":"string"});
    }
    let fog_distance = json!({"type":"number","minimum":0,"maximum":rustudio_core::mech::FOG_END_MAX});
    let lighting = tool == "set_lighting";
    if !lighting {
        let more = json!({
            "Position":xyz,"Rotation":xyz,
            "CFrame":{"type":"array","minItems":12,"maxItems":12,"items":{"type":"number"},"description":"XYZ and row-major orthonormal 3x3 rotation, instead of Position/Rotation"},
            "Size":xyz,"Shape":{"enum":["Block","Ball","Cylinder","Wedge","CornerWedge"]},"Material":{"type":"string"},
            "Transparency":unit,"Reflectance":unit,"Anchored":boolean,"CanCollide":boolean,"CastShadow":boolean,
            "PrimaryPart":{"type":["string","null"]}
        });
        for fields in [more, atmosphere.clone(), sky.clone()] {
            if let (Some(dst), J::Object(src)) = (props.as_object_mut(), fields) {
                dst.extend(src);
            }
        }
    }
    let mut op = json!({"op":{"enum":["create","update","clone","reparent","delete"]},"path":path,"parent":path,
        "name":{"type":"string","minLength":1},"class":{"type":"string"},
        "properties":{"type":"object","properties":props,"additionalProperties":false}});
    if lighting {
        op["class"] = json!({"enum":["PointLight","SpotLight","SurfaceLight"]});
    } else {
        op["children"] = json!({"type":"array","minItems":1,"items":{"type":"object","required":["class"]},
            "description":"Nested create operations. Parent and op are implicit."});
    }
    let ops = json!({"type":"array","minItems":1,"maxItems":4096,"items":{"type":"object","required":["op"],"properties":op,"additionalProperties":false}});
    if !lighting {
        return json!({"operations":ops});
    }
    json!({
        "properties":{"type":"object","additionalProperties":false,"properties":{
            "ClockTime":{"type":"number","minimum":0,"maximum":24},"TimeOfDay":{"type":"string","description":"HH:MM:SS, exclusive with ClockTime"},
            "Brightness":positive,"Ambient":color,"OutdoorAmbient":color,"GlobalShadows":boolean,
            "FogStart":fog_distance,"FogEnd":fog_distance,"FogColor":color,"ExposureCompensation":{"type":"number"},"GeographicLatitude":{"type":"number"}
        }},
        "Atmosphere":{"type":["object","null"],"additionalProperties":false,"properties":atmosphere},
        "Sky":{"type":["object","null"],"additionalProperties":false,"properties":sky},
        "lights":ops
    })
}
