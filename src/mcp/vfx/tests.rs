use super::*;
use rustudio_engine::runtime::{RunMode, Side, World};

#[test]
fn create_once_and_reject_unsafe_edits_without_losing_redo() {
    let mut d = Document::new_place();
    let n = d.undo_len();
    let args = json!({"kind":"smoke","position":[1,2,3]});
    let j = create(&mut d, &args).unwrap();
    assert_eq!(d.undo_len(), n + 1);
    assert_eq!(j["max_triangles"], 168);
    let host = tree::resolve(&d, j["path"].as_str().unwrap()).unwrap();
    assert_eq!(d.prop(host, "CanCollide"), Some(Variant::Bool(false)));
    assert!(create(&mut d, &args).is_err());
    d.undo().unwrap();
    assert!(!d.exists(host));
    let mark = (d.revision, d.undo_len(), d.can_redo().map(str::to_owned));
    for bad in [
        json!({"kind":"fire","body_part":"Head\"; error() --"}),
        json!({"kind":"fire","attach_to":"Workspace"}),
        json!({"kind":"smoke","position":[1e20,0,0]}),
        json!({"kind":"vortex","body_part":"Left Arm","position":[0,0,0]}),
        json!({"kind":"other","position":[0,0,0]}),
        json!({"kind":"fire","position":[0,0,0],"layers":5}),
        json!({"kind":"fire","position":[0,0,0],"source":"error()"}),
    ] {
        assert!(create(&mut d, &bad).is_err(), "{bad}");
        assert_eq!(mark, (d.revision, d.undo_len(), d.can_redo().map(str::to_owned)));
    }
    d.redo().unwrap();
    assert!(d.exists(host));
    let script = tree::resolve(&d, j["script"].as_str().unwrap()).unwrap();
    assert_eq!(d.explicit_enum_u32(script, "RunContext"), Some(2));
}

#[test]
fn attached_controllers_share_a_place_budget() {
    let mut d = Document::new_place();
    let part = d.insert(d.workspace().unwrap(), InstanceBuilder::new("Part").with_name("Arm"));
    d.insert(part, InstanceBuilder::new("Attachment").with_name("Grip"));
    for i in 0..=tuning::MAX_EFFECTS {
        let j = create(
            &mut d,
            &json!({"kind":"vortex","attach_to":"Workspace.Arm.Grip","name":format!("Effect{i}")}),
        );
        assert_eq!(j.is_ok(), i < tuning::MAX_EFFECTS);
    }
}

#[test]
fn play_client_deforms_fixed_meshes_tracks_limb_and_reduces_load() {
    let mut d = Document::new_place();
    let players = d.find_child(d.dom.root_ref(), "Players").unwrap();
    let rig = d.insert(d.workspace().unwrap(), InstanceBuilder::new("Model"));
    let hand = d.insert(rig, InstanceBuilder::new("Part").with_name("RightHand"));
    let player = d.insert(players, InstanceBuilder::new("Player").with_property("Character", rig));
    d.dom
        .get_by_ref_mut(players)
        .unwrap()
        .properties
        .insert(ustr("LocalPlayer"), Variant::Ref(player));
    let scripts: Vec<_> = ["fire", "smoke", "vortex"]
        .iter()
        .map(|kind| {
            let j = create(&mut d, &json!({"kind":kind,"body_part":"RightHand","offset":[0,1,0]})).unwrap();
            tree::resolve(&d, j["script"].as_str().unwrap()).unwrap()
        })
        .collect();
    let mut world = World::new(d, RunMode::Play);
    assert!(!world.runs_here(scripts[0]));
    world.side = Side::Client;
    world.client_joined = true;
    let rt = crate::studio_hooks::new_runtime().unwrap();
    rt.enter(world);
    rt.bind_globals().unwrap();
    for script in scripts {
        rt.start_collected(script);
    }
    let rs = {
        let w = rt.world_mut().unwrap();
        w.d().find_child(w.d().dom.root_ref(), "RunService").unwrap()
    };
    let tick = |dt| {
        rt.fire(rs, "Heartbeat", vec![mlua::Value::Number(dt)]);
        rt.step(dt);
    };
    for _ in 0..10 {
        tick(1. / 60.);
    }
    rt.lua
        .load(
            r#"
        for _, kind in {"fire", "smoke", "vortex"} do
            local layers = workspace["VFX_"..kind]:GetChildren()
            assert(#layers == 3)
            for _, p in layers do
                assert(p:IsA("MeshPart") and p.Anchored and not p.CanCollide and not p.CanQuery)
                local mesh = p.MeshContent.Object
                assert(mesh.FixedSize and #mesh:GetVertices() == 30)
                assert(#mesh:GetFaces() == (kind == "vortex" and 60 or 56))
            end
        end
    "#,
        )
        .exec()
        .unwrap();
    let sample = || {
        rt.lua
            .load(
                r#"
        local p = workspace.VFX_fire.fire1
        local m = p.MeshContent.Object
        return m:GetPosition(m:GetVertices()[5]).X, p.Position.X, p.Position.Y, workspace.VFX_fire.fire3.Transparency
    "#,
            )
            .eval::<(f32, f32, f32, f32)>()
            .unwrap()
    };
    let before = sample();
    let pose = Xform::from_rotation_deg(Vec3::new(2., 3., 4.), Vec3::ZERO);
    rt.apply_prop(hand, "CFrame", Variant::CFrame(pose.to_cframe()));
    for _ in 0..8 {
        tick(1. / 20.);
    }
    let (x, px, py, transparency) = sample();
    assert_ne!(x, before.0);
    assert_eq!((px, py), (2., 4.));
    assert_eq!(transparency, 1.);
    for _ in 0..60 {
        tick(1. / 60.);
    }
    assert!(sample().3 < 1.);
    let output = rt.leave().output;
    assert!(
        !output
            .iter()
            .any(|(level, _)| *level == rustudio_core::log::Level::Error),
        "{output:?}"
    );
}
