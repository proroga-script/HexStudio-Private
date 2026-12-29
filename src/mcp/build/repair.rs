//! Measure and repair primitive builds in the batch editor's COW transaction.
//! No speculative writes to the open document, including on cancellation,
//! invalid geometry, unsatisfiable expectations or an exhausted pass budget.
use super::*;
use rustudio_core::{doc, mech::validation::*};
use std::collections::HashSet;

impl Editor {
    pub(in crate::mcp) fn mcp_build_compare_fix(&mut self, a: &J) -> R<ToolResult> {
        self.mcp_writable()?;
        if self.mcp_is_live() || self.game.is_play_starting() {
            return Err("build_compare_fix requires local Edit with no pending Play".into());
        }
        run(&mut self.game.doc, a).map(ToolResult::structured)
    }
}

struct Check {
    r: Ref,
    center: Option<Vec3>,
    size: Option<Vec3>,
    tolerance: f32,
}

fn primitive(name: &str) -> bool {
    matches!(name, "Part" | "WedgePart" | "CornerWedgePart")
}

fn run(d: &mut Document, a: &J) -> R<J> {
    fields(a, &["operations", "checks", "max_iterations", "commit"])?;
    let commit = a
        .get("commit")
        .map_or(Some(false), J::as_bool)
        .ok_or("commit must be boolean")?;
    let passes = integer(a, "max_iterations", 2, 0, MAX_REPAIRS)?;
    let ops = a["operations"]
        .as_array()
        .filter(|o| (1..=MAX_EDITS).contains(&o.len()))
        .ok_or("expected 1–128 operations")?;
    let checks = a["checks"]
        .as_array()
        .filter(|c| (1..=MAX_CHECKS).contains(&c.len()))
        .ok_or("expected 1–32 checks")?;
    for op in ops {
        match string(op, "op")? {
            "create" if primitive(string(op, "class")?) => {
                fields(op, &["op", "class", "name", "parent", "properties"])?;
                string(op, "name")?;
            }
            "update" => fields(op, &["op", "path", "properties"])?,
            _ => return Err("only create or update simple parts in Workspace".into()),
        }
        if ["Name", "Parent", "PrimaryPart"]
            .iter()
            .any(|k| op["properties"].get(k).is_some())
        {
            return Err("no renaming, reference changes or reparenting in repair batches".into());
        }
    }

    // An Err carrying a report discards even a successful dry run, leaving
    // selection, revision, pending script changes and redo completely intact.
    let result = d.edit_atomically("Build and verify (MCP)", |stage| {
        let report = solve(stage, &a["operations"], checks, passes).map_err(Err)?;
        if commit && report["passed"] == true {
            Ok(report)
        } else {
            Err(Ok(report))
        }
    });
    let (mut result, committed) = match result {
        Ok(report) => (report, true),
        Err(report) => (report?, false),
    };
    result["committed"] = json!(committed);
    result["dry_run"] = json!(!commit);
    result["place_revision"] = json!(d.place_revision);
    Ok(result)
}

fn solve(d: &mut Document, ops: &J, checks: &[J], passes: u32) -> R<J> {
    let touched = edit::stage_primitives(d, ops)?;
    let ws = d.workspace().ok_or("missing Workspace")?;
    for &r in &touched {
        if !d.in_world(ws, r) || !d.class_of(r).is_some_and(|c| primitive(&c)) {
            return Err("only simple Workspace parts may be edited".into());
        }
    }
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    for c in checks {
        fields(c, &["path", "center", "size", "tolerance"])?;
        let r = resolve(d, string(c, "path")?, "path")?;
        if !touched.contains(&r) || !seen.insert(r) {
            return Err("each check must address a distinct part from this batch".into());
        }
        let center = c.get("center").map(|v| vec3(v, "center")).transpose()?;
        let size = c.get("size").map(|v| vec3(v, "size")).transpose()?;
        if (center.is_none() && size.is_none()) || size.is_some_and(|s| s.min_element() <= 0.) {
            return Err("provide an expected center or positive world size".into());
        }
        let tolerance = c
            .get("tolerance")
            .map(|v| number(v, "tolerance", 0., 1.))
            .transpose()?
            .unwrap_or(TOLERANCE);
        targets.push(Check {
            r,
            center,
            size,
            tolerance,
        });
    }
    let mut history = Vec::new();
    for iteration in 0..=passes {
        let mut fixes = Vec::new();
        let mut remaining = Vec::new();
        for c in &targets {
            let b = spatial::part_bounds(d, c.r)?;
            let actual = (b.max - b.min).as_vec3();
            let shift = c
                .center
                .map(|v| v - b.center().as_vec3())
                .filter(|v| v.abs().max_element() > c.tolerance);
            let extent = c.size.filter(|v| (*v - actual).abs().max_element() > c.tolerance);
            if shift.is_none() && extent.is_none() {
                continue;
            }
            let mut props = json!({});
            let xf = doc::xform_of(d, c.r).ok_or("missing part frame")?;
            if let Some(delta) = shift {
                props["Position"] = json!(xf.pos + delta);
            }
            if let Some(goal) = extent {
                // For blocks, world extent = abs(rotation) * local size. A
                // singular system or a non-box shape is remeasured, never
                // accepted on the strength of a predicted size.
                let m = xf.rot.abs();
                let candidate = if m.determinant().abs() > f32::EPSILON {
                    m.inverse() * goal
                } else {
                    Vec3::ZERO
                };
                if candidate.is_finite() && candidate.min_element() >= 0.001 && candidate.max_element() <= 2048. {
                    props["Size"] = json!(candidate);
                }
            }
            remaining.push(
                json!({"path":tree::path(d,c.r),"actual":b.json(),"expected_center":c.center,
                "expected_size":c.size,"tolerance":c.tolerance,"proposed":props}),
            );
            if props.as_object().is_some_and(|p| !p.is_empty()) {
                fixes.push((c.r, props));
            }
        }
        let stalled = history.last() == Some(&remaining) || fixes.is_empty();
        if remaining.is_empty() || iteration == passes || stalled {
            return Ok(
                json!({"passed":remaining.is_empty(),"iterations":iteration,"history":history,
                "remaining":remaining,"stop_reason":if remaining.is_empty() {"passed"} else if stalled {"no_progress"} else {"iteration_limit"}}),
            );
        }
        history.push(remaining);
        for (r, props) in fixes {
            properties::apply(d, r, &props)?;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> J {
        json!({"operations":[{"op":"create","class":"Part","name":"Verify","parent":"Workspace",
            "properties":{"Position":[1,2,3],"Size":[2,2,2],"Rotation":[0,90,0]}}],
            "checks":[{"path":"Workspace.Verify","center":[4,5,6],"size":[1,2,3]}]})
    }
    #[test]
    fn dry_run_fixes_then_commits_one_step_and_undo_restores() {
        let mut d = Document::new_place();
        let mark = (d.revision, d.undo_len());
        let mut a = request();
        let dry = run(&mut d, &a).unwrap();
        assert_eq!(dry["passed"], true);
        assert_eq!(dry["committed"], false);
        assert_eq!((d.revision, d.undo_len()), mark);
        a["commit"] = json!(true);
        let result = run(&mut d, &a).unwrap();
        assert_eq!(result["committed"], true);
        assert_eq!(result["iterations"], 1);
        assert_eq!(d.undo_len(), mark.1 + 1);
        let r = tree::resolve(&d, "Workspace.Verify").unwrap();
        assert_eq!(
            spatial::part_bounds(&d, r).unwrap().center().as_vec3(),
            Vec3::new(4., 5., 6.)
        );
        d.undo().unwrap();
        assert!(!d.exists(r));
        let redo = d.can_redo().unwrap().to_owned();
        let rev = d.revision;
        a["max_iterations"] = json!(0);
        let report = run(&mut d, &a).unwrap();
        assert_eq!(report["committed"], false);
        assert_eq!(report["remaining"].as_array().unwrap().len(), 1);
        a["max_iterations"] = json!(5);
        assert!(run(&mut d, &a).is_err());
        assert_eq!(d.revision, rev);
        assert_eq!(d.can_redo(), Some(redo.as_str()));
    }
    #[test]
    fn impossible_ball_and_unsafe_operations_are_discarded() {
        let mut d = Document::new_place();
        let mut a = request();
        a["commit"] = json!(true);
        a["operations"][0]["properties"]["Shape"] = json!("Ball");
        let before = d.revision;
        let j = run(&mut d, &a).unwrap();
        assert_eq!(j["passed"], false);
        assert!(!j["remaining"].as_array().unwrap().is_empty());
        assert!(j["iterations"].as_u64().unwrap() <= 2);
        for op in [
            json!({"op":"delete","path":"Workspace"}),
            json!({"op":"create","class":"Script","parent":"Workspace"}),
            json!({"op":"create","class":"Part","parent":"Workspace","name":"Other"}),
        ] {
            a["operations"] = json!([op]);
            assert!(run(&mut d, &a).is_err());
        }
        assert_eq!(before, d.revision);
    }
}
