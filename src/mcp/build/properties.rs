//! Strict building properties. Keep project-file enum and CFrame conventions,
//! without accepting its raw typed escape hatch for arbitrary property names.
use glam::{Mat3, Vec3};
use rbx_dom_weak::{
    types::{Color3, Color3uint8, Ref, Variant},
    ustr,
};
use rustudio_core::{
    doc::{self, Document},
    math::{rv3, Xform},
    mech, project_values,
};
use serde_json::{json, Value as J};

use super::{number, tree, vec3, R};

const PART: &[&str] = &[
    "Size",
    "Shape",
    "Material",
    "Color",
    "Transparency",
    "Reflectance",
    "Anchored",
    "CanCollide",
    "CastShadow",
];
const ENV: &[&str] = &[
    "ClockTime",
    "TimeOfDay",
    "Brightness",
    "Ambient",
    "OutdoorAmbient",
    "FogColor",
    "FogStart",
    "FogEnd",
    "GlobalShadows",
    "ExposureCompensation",
    "GeographicLatitude",
];
const ATMOSPHERE: &[&str] = &["Color", "Decay", "Density", "Glare", "Haze", "Offset"];
const SKY: &[&str] = &[
    "SkyboxBk",
    "SkyboxDn",
    "SkyboxFt",
    "SkyboxLf",
    "SkyboxRt",
    "SkyboxUp",
    "SkyboxOrientation",
    "CelestialBodiesShown",
    "MoonAngularSize",
    "SunAngularSize",
    "MoonTextureId",
    "SunTextureId",
    "StarCount",
];
const POINT: &[&str] = &["Brightness", "Color", "Enabled", "Shadows", "Range"];
const DIRECTED: &[&str] = &["Brightness", "Color", "Enabled", "Shadows", "Range", "Angle", "Face"];

fn keys(class: &str) -> &'static [&'static str] {
    match class {
        "Lighting" => ENV,
        "Atmosphere" => ATMOSPHERE,
        "Sky" => SKY,
        "PointLight" => POINT,
        "SpotLight" | "SurfaceLight" => DIRECTED,
        c if c != "Terrain" && doc::is_a(c, "BasePart") => PART,
        _ => &[],
    }
}

pub(super) fn read_into(item: &mut J, d: &Document, r: Ref, class: &str) {
    for &k in keys(class) {
        if let Some(v) = d.prop(r, k) {
            item[k] = match &v {
                Variant::Float32(_) | Variant::Float64(_) | Variant::Vector3(_) | Variant::Color3(_) => {
                    tree::attribute_json(&v)
                }
                _ => tree::value_json(class, k, &v),
            };
        }
    }
}

pub(super) fn lighting(d: &Document) -> R<J> {
    let l = d
        .find_child(d.dom.root_ref(), "Lighting")
        .ok_or("Lighting service missing")?;
    let mut result = json!({"path":tree::path(d,l),"Atmosphere":null,"Sky":null});
    read_into(&mut result, d, l, "Lighting");
    let hours = rustudio_render::lighting::clock_hours(d.prop(l, "ClockTime"), d.prop(l, "TimeOfDay"));
    result["ClockTime"] = json!(hours);
    result["TimeOfDay"] = json!(mech::format_time_of_day(hours));
    for class in ["Atmosphere", "Sky"] {
        if let Some(r) = d.find_child(l, class) {
            let mut entry = json!({"path":tree::path(d,r),"id":tree::id(r)});
            read_into(&mut entry, d, r, class);
            result[class] = entry;
        }
    }
    let mut lights = Vec::new();
    if let Some(ws) = d.workspace() {
        for i in d.dom.descendants_of(ws) {
            let class = i.class.as_str();
            if matches!(class, "PointLight" | "SpotLight" | "SurfaceLight") {
                let r = i.referent();
                let mut entry = json!({"ClassName":class,"path":tree::path(d,r),"Parent":tree::path(d,i.parent()),"id":tree::id(r)});
                read_into(&mut entry, d, r, class);
                lights.push(entry);
            }
        }
    }
    result["lights"] = json!(lights);
    Ok(result)
}

fn color(v: &J, part: bool) -> R<Variant> {
    let normalized = if let Some(s) = v.as_str() {
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("expected #RRGGBB".into());
        }
        let n = u32::from_str_radix(hex, 16).map_err(|_| "expected #RRGGBB")?;
        Vec3::new((n >> 16) as f32, ((n >> 8) & 255) as f32, (n & 255) as f32) / 255.
    } else {
        let rgb = vec3(v, "RGB")?;
        if rgb.min_element() < 0. || rgb.max_element() > 255. {
            return Err("RGB components must be in 0..255".into());
        }
        if rgb.max_element() <= 1. {
            rgb
        } else {
            if rgb.fract() != Vec3::ZERO {
                return Err("expected integer RGB bytes or normalized channels".into());
            }
            rgb / 255.
        }
    };
    if part {
        let [r, g, b] = (normalized * 255.).round().to_array().map(|x| x as u8);
        Ok(Variant::Color3uint8(Color3uint8::new(r, g, b)))
    } else {
        Ok(Variant::Color3(Color3::new(normalized.x, normalized.y, normalized.z)))
    }
}

pub(super) fn size(class: &str, s: Vec3) -> R<Variant> {
    if mech::clamp_part_size(s, class == "TrussPart") != s || !s.is_finite() {
        return Err(format!(
            "Size: expected {}..={} studs per axis (TrussPart must fit its grid)",
            mech::MIN_PART_SIZE,
            mech::MAX_PART_SIZE
        ));
    }
    Ok(Variant::Vector3(rv3(s)))
}

fn value(class: &str, key: &str, v: &J) -> R<Variant> {
    if !keys(class).contains(&key) {
        return Err(format!("unsupported property for {class}"));
    }
    if v.is_object() {
        return Err("expected a plain property value".into());
    }
    match key {
        "Color" | "Ambient" | "OutdoorAmbient" | "FogColor" | "Decay" => return color(v, doc::is_a(class, "BasePart")),
        "Size" => return size(class, vec3(v, key)?),
        "SkyboxOrientation" => return Ok(Variant::Vector3(rv3(vec3(v, key)?))),
        "Shape" | "Material" | "Face" if !v.is_string() => return Err("expected an enum name".into()),
        "TimeOfDay" => {
            let s = v.as_str().ok_or("expected HH:MM:SS")?;
            let valid = s.len() == 8
                && s.split(':').enumerate().all(|(i, x)| {
                    x.len() == 2
                        && x.bytes().all(|b| b.is_ascii_digit())
                        && x.parse::<u8>().is_ok_and(|n| n < if i == 0 { 24 } else { 60 })
                });
            if !valid && s != "24:00:00" {
                return Err("expected HH:MM:SS (00:00:00 to 24:00:00)".into());
            }
        }
        "StarCount" => {
            if !v.as_u64().is_some_and(|x| x <= i32::MAX as u64) {
                return Err("expected a non-negative integer".into());
            }
        }
        "Enabled" | "Shadows" | "Anchored" | "CanCollide" | "CastShadow" | "GlobalShadows" | "CelestialBodiesShown" => {
            if !v.is_boolean() {
                return Err("expected a boolean".into());
            }
        }
        "Material" | "Shape" | "Face" => {}
        _ if class == "Sky" && !key.ends_with("AngularSize") => {
            if !v.is_string() {
                return Err("expected a content ID string".into());
            }
        }
        _ => {
            let (lo, hi) = match key {
                "Transparency" | "Reflectance" | "Density" => (0., 1.),
                "Offset" => (-1., 1.),
                "Angle" => (0., mech::LIGHT_MAX_ANGLE),
                "Range" => (0., mech::LIGHT_MAX_RANGE),
                "ClockTime" => (0., mech::CLOCK_TIME_MAX),
                "FogEnd" | "FogStart" => (0., mech::FOG_END_MAX),
                "Haze" | "Glare" => (0., 10.),
                "GeographicLatitude" => (-90., 90.),
                "ExposureCompensation" => (-5., 5.),
                _ => (0., 1e12),
            };
            number(v, key, lo, hi)?;
        }
    }
    project_values::resolve(class, key, v).map(|(_, value)| value)
}

/// Preserve exact quarter turns without rounding intentional small angles.
pub(super) fn rotation(degrees: Vec3) -> Mat3 {
    let angles = degrees % 360.;
    let rot = Xform::from_rotation_deg(Vec3::ZERO, angles).rot;
    if angles % 90. == Vec3::ZERO {
        Xform::round_rotation_if_exact(rot)
    } else {
        rot
    }
}

fn frame(d: &Document, r: Ref, class: &str, p: &J) -> R<Xform> {
    if !doc::is_a(class, "BasePart") && !doc::is_a(class, "Attachment") {
        return Err(format!(
            "{class}.CFrame: expected a part or attachment, use transform_group for groups"
        ));
    }
    if let Some(v) = p.get("CFrame") {
        if p.get("Position").is_some() || p.get("Rotation").is_some() {
            return Err("CFrame: conflicts with Position or Rotation".into());
        }
        let arr = v
            .as_array()
            .filter(|a| a.len() == 12)
            .ok_or("CFrame: expected [x,y,z,r00,...,r22]")?;
        let mut n = [0.; 12];
        for (i, x) in arr.iter().enumerate() {
            n[i] = number(x, &format!("CFrame[{i}]"), -super::COORD_LIMIT, super::COORD_LIMIT)?;
        }
        let rot = Mat3::from_cols_array(&[n[3], n[4], n[5], n[6], n[7], n[8], n[9], n[10], n[11]]).transpose();
        if !(rot.transpose() * rot).abs_diff_eq(Mat3::IDENTITY, 1e-5) || (rot.determinant() - 1.).abs() > 1e-5 {
            return Err("CFrame: expected a right-handed orthonormal rotation".into());
        }
        return Ok(Xform {
            pos: Vec3::new(n[0], n[1], n[2]),
            rot,
        });
    }
    let mut xf = match d.prop(r, "CFrame") {
        Some(Variant::CFrame(cf)) => Xform::from_cframe(&cf),
        _ => Xform {
            pos: Vec3::ZERO,
            rot: Mat3::IDENTITY,
        },
    };
    if let Some(v) = p.get("Position") {
        xf.pos = vec3(v, "Position")?;
    }
    if let Some(v) = p.get("Rotation") {
        xf.rot = rotation(vec3(v, "Rotation")?);
    }
    Ok(xf)
}

pub(super) fn apply(d: &mut Document, r: Ref, p: &J) -> R<()> {
    let class = d.class_of(r).ok_or("missing target")?;
    let props = p.as_object().ok_or("properties: expected an object")?;
    if props.contains_key("TimeOfDay") && props.contains_key("ClockTime") {
        return Err("TimeOfDay: conflicts with ClockTime".into());
    }
    let mut sets = Vec::new();
    if ["Position", "Rotation", "CFrame"]
        .iter()
        .any(|k| props.contains_key(*k))
    {
        let xf = frame(d, r, &class, p)?;
        sets.push((r, ustr("CFrame"), Variant::CFrame(xf.to_cframe())));
    }
    for (k, v) in props {
        if matches!(k.as_str(), "CFrame" | "Position" | "Rotation") {
            continue;
        }
        let val = value(&class, k, v).map_err(|e| format!("{k}: {e}"))?;
        sets.push((r, ustr(k), val));
    }
    d.set_props("Properties", sets, None);
    Ok(())
}
