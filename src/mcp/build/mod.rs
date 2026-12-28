//! Scene construction tools. All reads, verification and framing use the
//! same document geometry, including edits made earlier in the same batch.
mod edit;
mod properties;
pub(super) mod schema;
mod spatial;
mod ui_audit;
#[cfg(test)]
mod tests;
pub(super) mod vision;

use glam::Vec3;
use rbx_dom_weak::types::Ref;
use rustudio_core::doc::Document;
use serde_json::{json, Value as J};

use super::{server::ToolResult, tree, Step};
use crate::app::Editor;

type R<T> = Result<T, String>;

fn fields(a: &J, allowed: &[&str]) -> R<()> {
    let o = a.as_object().ok_or("expected an object")?;
    for k in o.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("{k}: unexpected field"));
        }
    }
    Ok(())
}

fn string<'a>(a: &'a J, key: &str) -> R<&'a str> {
    a.get(key)
        .and_then(J::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("{key}: expected a non-empty string"))
}

fn integer(a: &J, key: &str, default: u32, min: u32, max: u32) -> R<u32> {
    let Some(v) = a.get(key) else { return Ok(default) };
    v.as_u64()
        .and_then(|x| u32::try_from(x).ok())
        .filter(|x| (min..=max).contains(x))
        .ok_or_else(|| format!("{key}: expected an integer in {min}..={max}"))
}

fn number(v: &J, key: &str, min: f32, max: f32) -> R<f32> {
    v.as_f64()
        .filter(|n| (f64::from(min)..=f64::from(max)).contains(n))
        .map(|n| n as f32)
        .ok_or_else(|| format!("{key}: expected a number in {min}..={max}"))
}

// Leave room for signed grid indices, rounding and chunk offsets in the
// renderer. Apply this to computed transforms as well as incoming positions.
const COORD_LIMIT: f32 = (i32::MAX / 2) as f32;

fn vec3(v: &J, key: &str) -> R<Vec3> {
    let a = v
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or_else(|| format!("{key}: expected [x,y,z]"))?;
    let mut p = Vec3::ZERO;
    for (i, n) in a.iter().enumerate() {
        // Keep vector products and normalizations in the finite f32 domain.
        p[i] = number(n, &format!("{key}[{i}]"), -COORD_LIMIT, COORD_LIMIT)?;
    }
    Ok(p)
}

fn resolve(doc: &Document, path: &str, field: &str) -> R<Ref> {
    if path.trim().is_empty() {
        return Err(format!("{field}: invalid path {path:?}"));
    }
    let r = tree::resolve(doc, path).map_err(|e| format!("{field}: {e}"))?;
    if r != doc.dom.root_ref() && !doc.is_ancestor(doc.dom.root_ref(), r) {
        return Err(format!("{field}: detached instance"));
    }
    Ok(r)
}

fn target(doc: &Document, a: &J, key: &str) -> R<Ref> {
    if a.get(key).is_none() || a[key] == "scene" {
        doc.workspace().ok_or_else(|| format!("{key}: no Workspace"))
    } else {
        resolve(doc, string(a, key)?, key)
    }
}

/// Keep the path and id that callers of the original single-item tools
/// already consume. A malformed imported part may lack usable geometry.
pub(super) fn single_edit(doc: &Document, r: Ref, created: bool) -> ToolResult {
    let path = tree::path(doc, r);
    let (bounds, warnings) = match spatial::bounds(doc, r) {
        Ok(b) => (b.map(spatial::Bounds::json), vec![]),
        Err(e) => (None, vec![e]),
    };
    let (added, updated) = if created {
        (vec![&path], vec![])
    } else {
        (vec![], vec![&path])
    };
    ToolResult::structured(json!({
        "path":path,"id":tree::id(r),"created":added,"updated":updated,"deleted":[],
        "bounds":[{"path":path,"id":tree::id(r),"bounds":bounds}],"warnings":warnings,"errors":[]
    }))
}

fn failure(message: String) -> ToolResult {
    let mut result = ToolResult::structured(json!({
        "created": [], "updated": [], "deleted": [], "bounds": [], "warnings": [], "errors": [message]
    }));
    result.is_error = true;
    result
}

impl Editor {
    pub(super) fn mcp_build(&mut self, tool: &str, a: &J) -> Step {
        let answer = match tool {
            "capture_viewport" | "capture_multiview" => vision::start(self, a, tool == "capture_multiview"),
            "inspect_instance" | "inspect_scene" => {
                spatial::inspect(&self.game.doc, a, tool == "inspect_scene").map(|j| ToolResult::structured(j).into())
            }
            "measure_spatial" => spatial::measure(&self.game.doc, a).map(|j| ToolResult::structured(j).into()),
            "audit_ui" => ui_audit::audit(&self.game.doc, a).map(|j| ToolResult::structured(j).into()),
            "get_lighting" => fields(a, &[])
                .and_then(|_| properties::lighting(&self.game.doc))
                .map(|j| ToolResult::structured(j).into()),
            _ => self
                .mcp_writable()
                .and_then(|_| edit::mutate(&mut self.game.doc, tool, a))
                .map(|j| ToolResult::structured(j).into()),
        };
        answer.unwrap_or_else(|e| failure(e).into())
    }
}
