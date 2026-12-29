use std::collections::HashSet;

use rbx_dom_weak::{
    types::{Ref, Variant},
    ustr, InstanceBuilder,
};
use rustudio_core::{
    attachment,
    doc::{self, Document},
    math::Xform,
    mech,
};
use serde_json::{json, Value as J};

use super::{fields, number, properties, resolve, spatial, string, tree, vec3, R};

#[derive(Default)]
struct Batch {
    created: Vec<Ref>,
    updated: Vec<Ref>,
    deleted: Vec<String>,
    warnings: Vec<String>,
    primary: Vec<(Ref, J, String)>,
    ancestors: HashSet<Ref>,
    count: usize,
}

pub(super) fn mutate(d: &mut Document, tool: &str, a: &J) -> R<J> {
    d.edit_atomically(&format!("{tool} (MCP)"), |d| {
        let mut batch = Batch::default();
        match tool {
            "batch_mutate" | "build_hierarchy" => {
                fields(a, &["operations"])?;
                batch.operations(d, &a["operations"], None, "operations", false)?;
            }
            "transform_group" => batch.transform(d, a)?,
            "set_lighting" => batch.light(d, a)?,
            _ => return Err(format!("unknown edit {tool}")),
        }
        let mut report = batch.finish(d)?;
        if tool == "set_lighting" {
            report["lighting"] = properties::lighting(d)?;
        }
        Ok(report)
    })
}

/// The caller owns the outer edit_atomically transaction, including any
/// corrective writes and the decision to commit or discard the staged DOM.
pub(super) fn stage_primitives(d: &mut Document, ops: &J) -> R<HashSet<Ref>> {
    let mut batch = Batch::default();
    batch.operations(d, ops, None, "operations", false)?;
    batch.resolve_primary(d, true)?;
    Ok(batch.created.into_iter().chain(batch.updated).collect())
}

fn parent_of(d: &Document, r: Ref) -> R<Ref> {
    d.dom
        .get_by_ref(r)
        .map(|i| i.parent())
        .ok_or_else(|| "target no longer exists".into())
}

fn validate_parent(d: &Document, class: &str, parent: Ref) -> R<()> {
    let c = d.class_of(parent).ok_or("parent: missing instance")?;
    if doc::is_a(class, "Light") && !(doc::is_a(&c, "BasePart") || doc::is_a(&c, "Attachment")) {
        return Err("parent: lights require a BasePart or Attachment".into());
    }
    if matches!(class, "Sky" | "Atmosphere") && c != "Lighting" {
        return Err(format!("parent: {class} requires Lighting"));
    }
    Ok(())
}

impl Batch {
    fn operations(&mut self, d: &mut Document, ops: &J, parent: Option<Ref>, field: &str, lights: bool) -> R<()> {
        let ops = ops
            .as_array()
            .filter(|o| !o.is_empty())
            .ok_or_else(|| format!("{field}: expected a non-empty array"))?;
        for (i, op) in ops.iter().enumerate() {
            self.count += 1;
            if self.count > 4096 {
                return Err(format!("{field}: maximum 4096 operations including children"));
            }
            let key = format!("{field}[{i}]");
            self.operation(d, op, parent, &key, lights)
                .map_err(|e| format!("{key}.{e}"))?;
        }
        Ok(())
    }

    fn operation(&mut self, d: &mut Document, op: &J, implicit: Option<Ref>, key: &str, lights: bool) -> R<()> {
        let action = if implicit.is_some() && op.get("op").is_none() {
            "create"
        } else {
            string(op, "op")?
        };
        let allowed: &[&str] = match action {
            "create" => &["op", "parent", "class", "name", "properties", "children"],
            "update" | "clone" => &["op", "path", "parent", "name", "properties"],
            "reparent" => &["op", "path", "parent"],
            "delete" => &["op", "path"],
            _ => return Err("op: expected create, update, clone, reparent or delete".into()),
        };
        fields(op, allowed)?;
        if implicit.is_some() && action != "create" {
            return Err("op: nested children must be creates".into());
        }
        let mut props = op.get("properties").cloned().unwrap_or_else(|| json!({}));
        let map = props.as_object_mut().ok_or("properties: expected an object")?;
        let mut option = |k: &str, alias: &str| -> R<Option<String>> {
            let nested = map.remove(alias);
            if nested.is_some() && op.get(k).is_some() {
                return Err(format!("{k}: conflicts with properties.{alias}"));
            }
            op.get(k)
                .or(nested.as_ref())
                .map(|v| {
                    v.as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                        .ok_or_else(|| format!("{k}: expected a non-empty string"))
                })
                .transpose()
        };
        let parent = option("parent", "Parent")?
            .map(|p| resolve(d, &p, "parent"))
            .transpose()?;
        let name = option("name", "Name")?;
        if implicit.is_some() && parent.is_some() {
            return Err("parent: already supplied by children".into());
        }
        let parent = parent.or(implicit);
        let primary = map.remove("PrimaryPart");
        let creating = matches!(action, "create" | "clone");
        let r = if action == "create" {
            let class = string(op, "class")?;
            if !doc::is_creatable_class(class) || doc::is_singleton(class) {
                return Err(format!("class: cannot create {class:?}"));
            }
            let parent = parent.ok_or("parent: required for create")?;
            validate_parent(d, class, parent)?;
            d.insert(
                parent,
                InstanceBuilder::new(class).with_name(name.as_deref().unwrap_or(class)),
            )
        } else {
            let source = resolve(d, string(op, "path")?, "path")?;
            if !d.can_edit_structure(source) {
                return Err("path: services, singletons and the DataModel are protected".into());
            }
            if action == "clone" {
                // A clone must see links assigned earlier in the same batch.
                self.resolve_primary(d, false)?;
                let dest = parent.unwrap_or(parent_of(d, source)?);
                let class = d.class_of(source).ok_or("path: missing instance")?;
                validate_parent(d, &class, dest)?;
                if d.dom.descendants_of(source).take(65537).count() + self.created.len() > 65536 {
                    return Err("path: clone would exceed 65536 new instances".into());
                }
                d.clone_under(source, dest).ok_or("path: cannot clone")?
            } else {
                source
            }
        };
        let class = d.class_of(r).ok_or("path: missing instance")?;
        if lights && !doc::is_a(&class, "Light") {
            return Err("class: expected PointLight, SpotLight or SurfaceLight".into());
        }
        if !creating && (parent.is_some() || action == "delete") {
            let mut ancestor = parent_of(d, r)?;
            while let Some(i) = d.dom.get_by_ref(ancestor) {
                if attachment::is_model_host(&i.class) {
                    self.ancestors.insert(ancestor);
                }
                ancestor = i.parent();
            }
        }
        if action == "delete" {
            self.deleted.extend(d.subtree(r).into_iter().map(|x| tree::path(d, x)));
            if d.remove(&[r]) != 1 {
                return Err("path: deletion refused".into());
            }
            return Ok(());
        }
        if creating {
            self.created.extend(d.subtree(r));
        } else {
            if action == "reparent" && parent.is_none() {
                return Err("parent: required for reparent".into());
            }
            if action == "update" && parent.is_none() && name.is_none() && map.is_empty() && primary.is_none() {
                return Err("properties: update requires at least one change".into());
            }
            if let Some(dest) = parent {
                validate_parent(d, &class, dest)?;
                if dest == r || d.is_ancestor(r, dest) {
                    return Err("parent: would create a cycle".into());
                }
                if parent_of(d, r)? != dest && d.reparent(&[r], dest) != 1 {
                    return Err("parent: move refused".into());
                }
            }
            self.updated.push(r);
        }
        if let Some(n) = name {
            d.rename(r, &n);
        }
        if let Some(v) = primary {
            if !attachment::is_model_host(&class) {
                return Err("properties.PrimaryPart: requires a Model".into());
            }
            self.primary.push((r, v, format!("{key}.properties.PrimaryPart")));
        }
        properties::apply(d, r, &props).map_err(|e| format!("properties.{e}"))?;
        if let Some(children) = op.get("children") {
            self.operations(d, children, Some(r), "children", lights)?;
        }
        Ok(())
    }

    fn transform(&mut self, d: &mut Document, a: &J) -> R<()> {
        fields(a, &["path", "translation", "rotation", "scale", "pivot"])?;
        let root = resolve(d, string(a, "path")?, "path")?;
        let class = d.class_of(root).ok_or("path: missing group")?;
        if class != "Folder" && !attachment::is_model_host(&class) {
            return Err("path: expected Model or Folder".into());
        }
        if ["translation", "rotation", "scale"].iter().all(|k| a.get(*k).is_none()) {
            return Err("expected translation, rotation or scale".into());
        }
        let vector = |k: &str| a.get(k).map(|v| vec3(v, k)).transpose().map(|v| v.unwrap_or_default());
        let t = vector("translation")?.as_dvec3();
        let rot = properties::rotation(vector("rotation")?);
        let scale = a
            .get("scale")
            .map(|v| number(v, "scale", f32::MIN_POSITIVE, 1e12))
            .transpose()?
            .unwrap_or(1.);
        let center = spatial::required(d, root)?.center();
        let pivot = match a.get("pivot") {
            None => center,
            Some(v) if v == "center" => center,
            Some(v) if v == "model" && class != "Folder" => attachment::model_pivot(d, root).pos.as_dvec3(),
            Some(v) => vec3(v, "pivot")?.as_dvec3(),
        };
        let move_world = |xf: Xform| Xform {
            pos: (pivot + t + rot.as_dmat3() * ((xf.pos.as_dvec3() - pivot) * f64::from(scale))).as_vec3(),
            rot: rot * xf.rot,
        };
        // Model pivots can depend on child geometry. Read all poses before
        // writing any, and never transform a child twice for nested Models.
        let mut edits = Vec::new();
        for r in d.subtree(root) {
            let class = d.class_of(r).ok_or("missing descendant")?;
            let mut sets = Vec::new();
            let mut local_keys = Vec::new();
            if class != "Terrain" && doc::is_a(&class, "BasePart") {
                let xf = doc::xform_of(d, r).ok_or("part.CFrame: missing")?;
                let size = doc::vec3_of(d.prop(r, "Size")).ok_or("part.Size: missing")?;
                sets.push((r, ustr("CFrame"), Variant::CFrame(move_world(xf).to_cframe())));
                if scale != 1. {
                    sets.push((
                        r,
                        ustr("Size"),
                        properties::size(&class, size * scale)
                            .map_err(|e| format!("scale: {}.{e}", tree::path(d, r)))?,
                    ));
                    local_keys.push("PivotOffset");
                }
            } else if attachment::is_model_host(&class) {
                let xf = attachment::model_pivot(d, r);
                sets.push((r, ustr("WorldPivot"), Variant::CFrame(move_world(xf).to_cframe())));
            } else if scale != 1. {
                if doc::is_a(&class, "Attachment") {
                    local_keys.push("CFrame");
                }
                if doc::is_a(&class, "JointInstance") {
                    local_keys.extend(["C0", "C1"]);
                }
                if doc::is_a(&class, "Light") {
                    if let Some(range) = doc::f32_of(d.prop(r, "Range")) {
                        let next = range * scale;
                        if next > mech::LIGHT_MAX_RANGE {
                            return Err(format!(
                                "scale: {}.Range would exceed {}",
                                tree::path(d, r),
                                mech::LIGHT_MAX_RANGE
                            ));
                        }
                        sets.push((r, ustr("Range"), Variant::Float32(next)));
                    }
                }
            }
            for key in local_keys {
                if let Some(Variant::CFrame(cf)) = d.prop(r, key) {
                    let mut xf = Xform::from_cframe(&cf);
                    xf.pos *= scale;
                    sets.push((r, ustr(key), Variant::CFrame(xf.to_cframe())));
                }
            }
            for (_, key, value) in &sets {
                if let Variant::CFrame(cf) = value {
                    let pos = rustudio_core::math::v3(cf.position);
                    if !pos.is_finite() || pos.abs().max_element() > super::COORD_LIMIT {
                        return Err(format!(
                            "{}.{key}: transform outside renderer coordinate range",
                            tree::path(d, r)
                        ));
                    }
                }
            }
            if !sets.is_empty() {
                edits.push(sets);
                self.updated.push(r);
            }
        }
        for sets in edits {
            d.set_props("Transform", sets, None);
        }
        self.updated.push(root);
        Ok(())
    }

    fn light(&mut self, d: &mut Document, a: &J) -> R<()> {
        fields(a, &["properties", "Atmosphere", "Sky", "lights"])?;
        let l = d
            .find_child(d.dom.root_ref(), "Lighting")
            .ok_or("Lighting service missing")?;
        if let Some(p) = a.get("properties") {
            if !p.as_object().is_some_and(|m| !m.is_empty()) {
                return Err("properties: expected a non-empty object".into());
            }
            properties::apply(d, l, p).map_err(|e| format!("properties.{e}"))?;
            self.updated.push(l);
        }
        for class in ["Atmosphere", "Sky"] {
            let Some(p) = a.get(class) else { continue };
            let child = d.find_child(l, class);
            if p.is_null() {
                if let Some(r) = child {
                    self.deleted.extend(d.subtree(r).into_iter().map(|x| tree::path(d, x)));
                    if d.remove(&[r]) != 1 {
                        return Err(format!("{class}: removal refused"));
                    }
                }
                continue;
            }
            let r = if let Some(r) = child {
                self.updated.push(r);
                r
            } else {
                let r = d.insert(l, InstanceBuilder::new(class));
                self.created.push(r);
                r
            };
            properties::apply(d, r, p).map_err(|e| format!("{class}.{e}"))?;
        }
        if a["properties"].get("FogStart").is_some() || a["properties"].get("FogEnd").is_some() {
            let start = doc::f32_of(d.prop(l, "FogStart")).unwrap_or_default();
            let end = doc::f32_of(d.prop(l, "FogEnd")).unwrap_or(mech::FOG_END_MAX);
            if end - start < mech::FOG_MIN_SPAN {
                return Err(format!(
                    "properties.FogEnd: must exceed FogStart by at least {}",
                    mech::FOG_MIN_SPAN
                ));
            }
            if d.find_child(l, "Atmosphere").is_some() {
                self.warnings
                    .push("Atmosphere overrides Lighting fog in the renderer".into());
            }
        }
        if let Some(ops) = a.get("lights") {
            self.operations(d, ops, None, "lights", true)?;
        }
        if self.created.is_empty() && self.updated.is_empty() && self.deleted.is_empty() {
            return Err("set_lighting: no changes supplied".into());
        }
        Ok(())
    }

    fn resolve_primary(&mut self, d: &mut Document, final_pass: bool) -> R<()> {
        for (r, v, key) in std::mem::take(&mut self.primary) {
            let p = if v.is_null() {
                Ref::none()
            } else {
                let path = v.as_str().ok_or_else(|| format!("{key}: expected path or null"))?;
                let target = match resolve(d, path, &key) {
                    Ok(target) => target,
                    Err(_) if !final_pass => {
                        self.primary.push((r, v, key));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if !d.exists(r)
                    || !d.is_ancestor(r, target)
                    || !d.class_of(target).is_some_and(|c| doc::is_a(&c, "BasePart"))
                {
                    return Err(format!("{key}: expected a descendant BasePart"));
                }
                target
            };
            d.set_props("PrimaryPart", vec![(r, ustr("PrimaryPart"), Variant::Ref(p))], None);
        }
        Ok(())
    }

    fn finish(mut self, d: &mut Document) -> R<J> {
        self.resolve_primary(d, true)?;
        for r in self.ancestors {
            if let Some(Variant::Ref(p)) = d.prop(r, "PrimaryPart") {
                if p.is_some() && !d.is_ancestor(r, p) {
                    d.set_props(
                        "PrimaryPart",
                        vec![(r, ustr("PrimaryPart"), Variant::Ref(Ref::none()))],
                        None,
                    );
                    self.updated.push(r);
                    self.warnings
                        .push(format!("{}.PrimaryPart cleared after removal", tree::path(d, r)));
                }
            }
        }
        let mut seen = HashSet::new();
        self.created.retain(|&r| d.exists(r) && seen.insert(r));
        self.updated.retain(|&r| d.exists(r) && seen.insert(r));
        let mut map = std::collections::HashMap::new();
        'roots: for &r in &seen {
            let mut ancestor = parent_of(d, r)?;
            while let Some(i) = d.dom.get_by_ref(ancestor) {
                if seen.contains(&ancestor) {
                    continue 'roots;
                }
                ancestor = i.parent();
            }
            map.extend(spatial::index(d, &d.subtree(r))?);
        }
        let paths = |v: &[Ref]| v.iter().map(|&r| tree::path(d, r)).collect::<Vec<_>>();
        let bounds = self
            .created
            .iter()
            .chain(&self.updated)
            .map(|&r| json!({"path":tree::path(d,r),"id":tree::id(r),"bounds":map.get(&r).map(|b|b.json())}))
            .collect::<Vec<_>>();
        Ok(json!({"created":paths(&self.created),"updated":paths(&self.updated),
            "deleted":self.deleted,"bounds":bounds,"warnings":self.warnings,"errors":[]}))
    }
}
