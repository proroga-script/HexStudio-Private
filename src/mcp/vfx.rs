//! One ordinary place edit installs a client-side effect. Only validated
//! constants enter the fixed Luau template. No code runs during the edit.

use glam::Vec3;
use rbx_dom_weak::{
    types::{Enum, Variant, Vector3},
    ustr, InstanceBuilder,
};
use rustudio_core::{
    doc::{self, Document},
    math::Xform,
    mech::vfx as tuning,
};
use serde::Deserialize;
use serde_json::{json, Value as J};

use super::{settings::Group, tools::ToolDef, tree};

pub(super) const TOOL: ToolDef = ToolDef {
    name: "create_vfx",
    group: Group::Edit,
    write: true,
    doc_write: true,
    description: "Install a client Script for layered animated 3D meshes in Play. Choose exactly one of position (creates an invisible anchor), attach_to (Workspace BasePart or Attachment), or body_part (LocalPlayer limb name, follows respawns). Offset is local XYZ. Uses a mesh approximation of fire/smoke, no fluid simulation. One undo step.",
    props: Some(r#"{
        "kind":{"enum":["fire","smoke","vortex"]},
        "position":VEC3, "attach_to":PATH, "body_part":{"type":"string","maxLength":64},
        "offset":VEC3, "name":{"type":"string","maxLength":64},
        "scale":{"type":"number","minimum":0.1,"maximum":8,"default":1},
        "speed":{"type":"number","minimum":0.1,"maximum":3,"default":1},
        "turbulence":{"type":"number","minimum":0,"maximum":1,"default":0.65},
        "layers":{"type":"integer","minimum":2,"maximum":4,"default":3}
    }"#),
    required: &["kind"],
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    kind: String,
    name: Option<String>,
    position: Option<[f32; 3]>,
    attach_to: Option<String>,
    body_part: Option<String>,
    offset: Option<[f32; 3]>,
    scale: Option<f32>,
    speed: Option<f32>,
    turbulence: Option<f32>,
    layers: Option<u8>,
}

const MARKER: &str = "-- HexStudio procedural VFX v1\n";

pub(super) fn create(doc: &mut Document, args: &J) -> Result<J, String> {
    let a: Args = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
    let kind = match a.kind.as_str() {
        "fire" | "smoke" | "vortex" => &a.kind,
        _ => return Err("kind: expected fire, smoke or vortex".into()),
    };
    let name = a.name.unwrap_or_else(|| format!("VFX_{kind}"));
    if name.trim().is_empty() || name.chars().count() > 64 || name.contains(char::is_control) {
        return Err("name: expected a nonempty name of at most 64 characters".into());
    }
    let scale = a.scale.unwrap_or(1.);
    let speed = a.speed.unwrap_or(1.);
    let turbulence = a.turbulence.unwrap_or(0.65);
    let layers = a.layers.unwrap_or(tuning::DEFAULT_LAYERS);
    if !(0.1..=8.).contains(&scale)
        || !(0.1..=3.).contains(&speed)
        || !(0.0..=1.).contains(&turbulence)
        || !(2..=tuning::MAX_LAYERS).contains(&layers)
    {
        return Err("expected scale 0.1–8, speed 0.1–3, turbulence 0–1, layers 2–4".into());
    }
    let [x, y, z] = a.offset.unwrap_or_default();
    let workspace = doc.workspace().ok_or("no Workspace")?;
    let parent = match (&a.attach_to, &a.body_part, a.position) {
        (Some(path), None, None) => {
            let r = tree::resolve(doc, path)?;
            let class = doc.class_of(r).ok_or("attach_to: missing instance")?;
            if !doc.is_ancestor(workspace, r) || !(doc::is_a(&class, "BasePart") || doc::is_a(&class, "Attachment")) {
                return Err("attach_to: expected a Workspace part or attachment".into());
            }
            r
        }
        (None, Some(part), None) => {
            if part.trim().is_empty()
                || part.len() > 64
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b))
            {
                return Err("body_part: expected a limb name such as RightHand or Left Arm".into());
            }
            workspace
        }
        (None, None, Some(_)) => workspace,
        _ => return Err("provide exactly one of position, attach_to or body_part".into()),
    };
    if [x, y, z]
        .into_iter()
        .chain(a.position.into_iter().flatten())
        .any(|n| n.abs() > 1e6 || !n.is_finite())
    {
        return Err("position/offset: expected finite XYZ within one million studs".into());
    }
    if doc.dom.get_by_ref(parent).is_some_and(|i| {
        i.children()
            .iter()
            .any(|r| doc.dom.get_by_ref(*r).is_some_and(|child| child.name == name))
    }) {
        return Err("name: already present at the chosen parent, choose a different name".into());
    }
    // Count our own controllers, including user clones, without copying Source.
    let source = ustr("Source");
    if doc
        .dom
        .descendants_of(workspace)
        .filter(|i| {
            i.class == "Script"
                && matches!(i.properties.get(&source), Some(Variant::String(s)) if s.starts_with(MARKER))
        })
        .nth(tuning::MAX_EFFECTS - 1)
        .is_some()
    {
        return Err(format!(
            "limit of {} procedural effects in Workspace",
            tuning::MAX_EFFECTS
        ));
    }

    let body = a.body_part.map_or_else(|| "nil".to_string(), |s| format!("{s:?}"));
    let program = format!(
        "{MARKER}local kind, layers, scale, speed, turbulence = {kind:?}, {layers}, {scale}, {speed}, {turbulence}
local bodyPart, offset = {body}, CFrame.new({x}, {y}, {z})
local normalHz, economyHz, reduceMs, recoverMs = {}, {}, {}, {}
local distant, cull = {}, {}
{}",
        tuning::DEFORM_HZ,
        tuning::ECONOMY_HZ,
        tuning::REDUCE_MS,
        tuning::RECOVER_MS,
        tuning::DISTANT_STUDS,
        tuning::CULL_STUDS,
        include_str!("vfx/controller.luau")
    );
    doc.edit_atomically("Create procedural effect (MCP)", |d| {
        let host = if let Some(position) = a.position {
            let cf = Xform::from_rotation_deg(position.into(), Vec3::ZERO);
            d.insert(
                workspace,
                InstanceBuilder::new("Part")
                    .with_name(&name)
                    .with_property("CFrame", cf.to_cframe())
                    .with_property("Size", Vector3::new(0.2, 0.2, 0.2))
                    .with_property("Anchored", true)
                    .with_property("CanCollide", false)
                    .with_property("CanTouch", false)
                    .with_property("CanQuery", false)
                    .with_property("CastShadow", false)
                    .with_property("Transparency", 1.0_f32),
            )
        } else {
            parent
        };
        let script = d.insert(
            host,
            InstanceBuilder::new("Script")
                .with_name(if a.position.is_some() { "Animate" } else { &name })
                .with_property("RunContext", Enum::from_u32(2)) // Enum.RunContext.Client
                .with_property("Source", program),
        );
        let root = if a.position.is_some() { host } else { script };
        Ok(json!({
            "path":tree::path(d, root), "id":tree::id(root), "script":tree::path(d, script),
            "kind":kind,"layers":layers,"max_triangles":u32::from(layers) * if kind == "vortex" {60} else {56},
            "deform_hz":[tuning::ECONOMY_HZ,tuning::DEFORM_HZ],
            "preview":"Play, client view. Check Output for a SpecialMesh fallback warning."
        }))
    })
}

#[cfg(test)]
mod tests;
