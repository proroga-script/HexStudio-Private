use std::collections::HashMap;

use glam::{DVec3, Vec3};
use rbx_dom_weak::types::{Ref, Variant};
use rustudio_core::{
    attachment,
    doc::{self, Document},
    math::Xform,
};
use rustudio_physics::query_shapes as shapes;
use rustudio_render::render::{outline_triangles, MeshKind};
use serde_json::{json, Value as J};

use super::{fields, integer, properties, resolve, string, target, tree, R};

#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub min: DVec3,
    pub max: DVec3,
}

impl Bounds {
    pub fn center(self) -> DVec3 {
        (self.min + self.max) * 0.5
    }

    pub fn json(self) -> J {
        json!({"min":self.min, "max":self.max, "center":self.center(), "size":self.max-self.min})
    }

    fn union(&mut self, b: Self) {
        self.min = self.min.min(b.min);
        self.max = self.max.max(b.max);
    }

    pub fn corners(self) -> [DVec3; 8] {
        std::array::from_fn(|i| {
            DVec3::new(
                if i & 1 == 0 { self.min.x } else { self.max.x },
                if i & 2 == 0 { self.min.y } else { self.max.y },
                if i & 4 == 0 { self.min.z } else { self.max.z },
            )
        })
    }

    fn separation(self, b: Self) -> DVec3 {
        (b.min - self.max).max(self.min - b.max)
    }
}

struct Part {
    xf: Xform,
    size: Vec3,
    kind: u8,
}

impl Part {
    fn read(d: &Document, r: Ref) -> R<Option<Self>> {
        let class = d.class_of(r).ok_or("missing instance")?;
        if class == "Terrain" || !doc::is_a(&class, "BasePart") {
            return Ok(None);
        }
        let xf = doc::xform_of(d, r).ok_or_else(|| format!("{}.CFrame: missing", tree::path(d, r)))?;
        let size = doc::vec3_of(d.prop(r, "Size")).ok_or_else(|| format!("{}.Size: missing", tree::path(d, r)))?;
        if !xf.pos.is_finite() || !xf.rot.is_finite() || !size.is_finite() || size.min_element() <= 0.0 {
            return Err(format!("{}: invalid CFrame or Size", tree::path(d, r)));
        }
        Ok(Some(Self {
            xf,
            size,
            kind: shapes::kind_of(d, r, &class),
        }))
    }

    fn bounds(&self) -> Bounds {
        let p = self.xf.pos.as_dvec3();
        let m = self.xf.rot.as_dmat3();
        let h = self.size.as_dvec3() * 0.5;
        let extent = match self.kind {
            shapes::BALL => DVec3::splat(h.min_element()),
            shapes::CYLINDER => {
                // Roblox cylinders run along local X and keep their caps round.
                let axis = m.x_axis.abs();
                let radial = m.y_axis * m.y_axis + m.z_axis * m.z_axis;
                axis * h.x + DVec3::new(radial.x.sqrt(), radial.y.sqrt(), radial.z.sqrt()) * h.y.min(h.z)
            }
            shapes::WEDGE | shapes::CORNER_WEDGE => {
                let kind = if self.kind == shapes::WEDGE {
                    MeshKind::Wedge
                } else {
                    MeshKind::CornerWedge
                };
                let mut b = Bounds {
                    min: DVec3::INFINITY,
                    max: DVec3::NEG_INFINITY,
                };
                for v in outline_triangles(kind).iter().flatten() {
                    let pt = p + m * (v.as_dvec3() * self.size.as_dvec3());
                    b.min = b.min.min(pt);
                    b.max = b.max.max(pt);
                }
                return b;
            }
            _ => m.x_axis.abs() * h.x + m.y_axis.abs() * h.y + m.z_axis.abs() * h.z,
        };
        Bounds {
            min: p - extent,
            max: p + extent,
        }
    }
}

/// Accumulate bottom-up, once per descendant even when inspecting every node.
pub(super) fn index(d: &Document, refs: &[Ref]) -> R<HashMap<Ref, Bounds>> {
    let mut map = HashMap::new();
    for &r in refs.iter().rev() {
        let i = d.dom.get_by_ref(r).ok_or("instance disappeared")?;
        let own = if i.class == "Terrain" {
            rustudio_core::terrain::Voxels::from_dom(&d.dom)
                .transpose()?
                .and_then(|v| v.world_bounds())
                .map(|(lo, hi)| Bounds {
                    min: Vec3::from(lo).as_dvec3(),
                    max: Vec3::from(hi).as_dvec3(),
                })
        } else {
            Part::read(d, r)?.map(|p| p.bounds())
        };
        if let Some(b) = own {
            map.entry(r).or_insert(b).union(b);
        }
        // ViewportFrame descendants belong to a separate 3D scene.
        if i.class == "ViewportFrame" {
            continue;
        }
        if let Some(b) = map.get(&r).copied() {
            map.entry(i.parent()).or_insert(b).union(b);
        }
    }
    Ok(map)
}

pub(super) fn part_bounds(d: &Document, r: Ref) -> R<Bounds> {
    Ok(Part::read(d, r)?.ok_or("expected a part")?.bounds())
}

pub(super) fn bounds(d: &Document, r: Ref) -> R<Option<Bounds>> {
    Ok(index(d, &d.subtree(r))?.get(&r).copied())
}

pub(super) fn required(d: &Document, r: Ref) -> R<Bounds> {
    bounds(d, r)?.ok_or_else(|| format!("{} has no geometry", tree::path(d, r)))
}

fn describe(d: &Document, r: Ref, b: Option<Bounds>) -> R<J> {
    let i = d.dom.get_by_ref(r).ok_or("missing instance")?;
    let class = i.class.as_str();
    let mut item = json!({
        "id":tree::id(r), "path":tree::path(d,r), "Name":i.name, "ClassName":class,
        "Parent":i.parent().is_some().then(||tree::path(d,i.parent())),
        "children":i.children().len(), "bounds":b.map(Bounds::json)
    });
    let xf = if let Some(part) = Part::read(d, r)? {
        properties::read_into(&mut item, d, r, class);
        item["Size"] = json!(part.size);
        item["Shape"] = json!(match part.kind {
            shapes::BALL => "Ball",
            shapes::CYLINDER => "Cylinder",
            shapes::WEDGE => "Wedge",
            shapes::CORNER_WEDGE => "CornerWedge",
            shapes::TRUSS => "Truss",
            _ => "Block",
        });
        Some(part.xf)
    } else if attachment::is_model_host(class) {
        item["PrimaryPart"] = match d.prop(r, "PrimaryPart") {
            Some(Variant::Ref(p)) if d.exists(p) => json!(tree::path(d, p)),
            _ => J::Null,
        };
        Some(attachment::model_pivot(d, r))
    } else if doc::is_a(class, "Attachment") {
        attachment::world(d, r, false)
    } else {
        properties::read_into(&mut item, d, r, class);
        None
    };
    if let Some(xf) = xf {
        item["Position"] = json!(xf.pos);
        item["Rotation"] = json!(xf.rotation_deg());
        item["CFrame"] = tree::attribute_json(&Variant::CFrame(xf.to_cframe()));
    }
    Ok(item)
}

pub(super) fn inspect(d: &Document, a: &J, scene: bool) -> R<J> {
    if !scene {
        fields(a, &["path"])?;
        let r = resolve(d, string(a, "path")?, "path")?;
        return describe(d, r, bounds(d, r)?);
    }
    fields(a, &["path", "offset", "limit"])?;
    let r = target(d, a, "path")?;
    let offset = integer(a, "offset", 0, 0, u32::MAX)? as usize;
    let limit = integer(a, "limit", 200, 1, 2000)? as usize;
    let refs = d.subtree(r);
    let map = index(d, &refs)?;
    let items = refs
        .iter()
        .skip(offset)
        .take(limit)
        .map(|&x| describe(d, x, map.get(&x).copied()))
        .collect::<R<Vec<_>>>()?;
    let next = offset.saturating_add(items.len());
    Ok(
        json!({"path":tree::path(d,r),"bounds":map.get(&r).copied().map(Bounds::json),
        "items":items,"total":refs.len(),"next_offset":(next<refs.len()).then_some(next)}),
    )
}

pub(super) fn measure(d: &Document, a: &J) -> R<J> {
    fields(a, &["a", "b"])?;
    let gather = |key| -> R<_> {
        let root = resolve(d, string(a, key)?, key)?;
        let mut parts = Vec::new();
        let mut total: Option<Bounds> = None;
        for r in d.subtree(root) {
            if let Some(p) = Part::read(d, r)? {
                let b = p.bounds();
                total.get_or_insert(b).union(b);
                parts.push((p, b));
            }
        }
        Ok((
            total.ok_or_else(|| format!("{key}: expected a part or group with parts"))?,
            parts,
        ))
    };
    let (one, left) = gather("a")?;
    let (two, right) = gather("b")?;
    if left.len().saturating_mul(right.len()) > 1_000_000 {
        return Err("a/b: over one million part pairs, measure smaller groups".into());
    }
    let mut gap = f64::INFINITY;
    'search: for (p, b) in &left {
        for (q, c) in &right {
            let lower = b.separation(*c).max(DVec3::ZERO).length();
            if lower >= gap {
                continue;
            }
            // Aligned blocks have an exact double-precision shortcut.
            let aligned = |p: &Part| p.kind == shapes::BOX && p.xf.rot.to_cols_array().iter().all(|x| x.fract() == 0.);
            gap = gap.min(if aligned(p) && aligned(q) {
                lower
            } else {
                f64::from(
                    shapes::part_gap(&p.xf, p.size, p.kind, &q.xf, q.size, q.kind)
                        .ok_or("a/b: unsupported geometry")?,
                )
            });
            if gap == 0. {
                break 'search;
            }
        }
    }
    let delta = two.center() - one.center();
    let signed = one.separation(two);
    Ok(json!({"a":one.json(),"b":two.json(),"center_distance":delta.length(),
        "surface_gap":gap,"alignment_delta":delta,"min_delta":two.min-one.min,"max_delta":two.max-one.max,
        "axis_gap":signed.max(DVec3::ZERO),"penetration":(-signed).max(DVec3::ZERO),
        "axis_overlap":(one.max.min(two.max)-one.min.max(two.min)).max(DVec3::ZERO),
        "basis":"World AABBs (B minus A). Surface gap uses the closest primitive pair, with boxes for custom meshes."}))
}
