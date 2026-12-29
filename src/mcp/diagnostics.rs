//! Play measurements are taken from actual viewport draws, never MCP polls.
//! A baseline survives Stop so the same place can be edited and played again.
use std::collections::VecDeque;

use rustudio_core::{
    log::LogLine,
    mech::validation::*,
    time::{Duration, Instant},
};
use serde_json::{json, Value as J};

use super::{clip_text, server::ToolResult, OutputMirror};
use crate::app::Editor;

#[derive(Default)]
pub(super) struct Diagnostics {
    active: bool,
    current: Option<Sample>,
    baseline: Option<J>,
}

#[derive(Default)]
struct Sample {
    mode: &'static str,
    title: String,
    last: Option<(u64, Instant)>,
    intervals: u64,
    elapsed_ms: f64,
    slow: u64,
    recent: VecDeque<f64>,
    output_from: u64,
    lost_lines: u64,
    errors: u64,
    script_errors: u64,
    examples: Vec<J>,
    gpu_at: Option<Instant>,
    allocated: Option<u64>,
    reserved: Option<u64>,
    peak: Option<u64>,
}

impl Sample {
    fn draw(&mut self, id: u64, now: Instant) {
        if let Some((previous, at)) = self.last {
            if previous == id {
                return;
            }
            let ms = now.duration_since(at).as_secs_f64() * 1000.;
            if ms > 0. {
                self.elapsed_ms += ms;
                self.intervals += 1;
                self.slow += u64::from(ms > 1000. / TARGET_FPS);
                if self.recent.len() == FRAME_HISTORY {
                    self.recent.pop_front();
                }
                self.recent.push_back(ms);
            }
        }
        self.last = Some((id, now));
    }

    fn output(&mut self, output: &OutputMirror) {
        if output.next == self.output_from {
            return;
        }
        let start = output.next.saturating_sub(output.lines.len() as u64);
        self.lost_lines += start.saturating_sub(self.output_from);
        let offset = self.output_from.saturating_sub(start) as usize;
        for line in output.lines.range(offset..) {
            if line.kind != "error" {
                continue;
            }
            self.errors += 1;
            let mut text = line.text.clone();
            let location = crate::output_panel::parse_script_location(&LogLine {
                level: line.level,
                at: line.at.clone(),
                text: text.clone(),
            });
            self.script_errors += u64::from(location.is_some());
            if self.examples.len() < ERROR_EXAMPLES {
                clip_text(&mut text, ERROR_BYTES);
                let (mut path, number) = location.unwrap_or_default();
                clip_text(&mut path, ERROR_BYTES);
                self.examples
                    .push(json!({"seq":line.seq,"at":line.at,"text":text,"script":path,"line":number}));
            }
        }
        self.output_from = output.next;
    }

    fn report(&self) -> J {
        let mut recent: Vec<_> = self.recent.iter().copied().collect();
        recent.sort_unstable_by(f64::total_cmp);
        let percentile = |p: usize| recent.get((recent.len() * p).div_ceil(100).saturating_sub(1)).copied();
        let mean = (self.intervals > 0).then(|| self.elapsed_ms / self.intervals as f64);
        json!({
            "title":self.title, "mode":self.mode, "target_fps":TARGET_FPS,
            "intervals":self.intervals,"measured_ms":self.elapsed_ms,"over_budget":self.slow,
            "fps":mean.map(|ms| 1000./ms), "mean_frame_ms":mean, "p95_frame_ms":percentile(95),
            "p99_frame_ms":percentile(99), "percentile_intervals":recent.len(),
            "gpu_source":if self.allocated.is_some() {"wgpu allocator"} else {"unavailable"},
            "gpu_allocated_bytes":self.allocated,"gpu_reserved_bytes":self.reserved,
            "gpu_sampled_peak_bytes":self.peak,
            "output_errors":self.errors, "luau_errors_with_location":self.script_errors,
            "errors":self.examples, "lost_output_lines":self.lost_lines
        })
    }
}

fn delta(before: &J, after: &J) -> J {
    let mut changes = json!({});
    for key in [
        "fps",
        "mean_frame_ms",
        "p95_frame_ms",
        "p99_frame_ms",
        "gpu_allocated_bytes",
        "gpu_reserved_bytes",
        "gpu_sampled_peak_bytes",
        "output_errors",
        "luau_errors_with_location",
    ] {
        changes[key] = json!(before[key].as_f64().zip(after[key].as_f64()).map(|(b, a)| a - b));
    }
    changes
}

impl Editor {
    pub(super) fn mcp_track_play(&mut self, previous_output: u64) {
        if !self.mcp.settings.groups.read {
            self.mcp.diagnostics = Diagnostics::default();
            return;
        }
        let active = self.game.play.is_some();
        if !active && !self.mcp.diagnostics.active {
            return;
        }
        if !self.mcp.diagnostics.active {
            self.mcp.diagnostics.current = Some(Sample {
                mode: self.mcp_mode(),
                title: self.game.doc.title.clone(),
                output_from: previous_output,
                ..Default::default()
            });
        }
        self.mcp.diagnostics.active = active;
        let drawn = if active && !self.app_suspended {
            self.mcp_drawn_count()
        } else {
            None
        };
        let Some(sample) = &mut self.mcp.diagnostics.current else {
            return;
        };
        sample.output(&self.mcp.output);
        if let Some(id) = drawn {
            sample.draw(id, Instant::now());
        } else if self.app_suspended {
            sample.last = None;
        }
        if active
            && sample
                .gpu_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(GPU_INTERVAL_S))
        {
            sample.gpu_at = Some(Instant::now());
            let gpu = self
                .game
                .render_state
                .as_ref()
                .and_then(|rs| rs.device.generate_allocator_report());
            sample.allocated = gpu.as_ref().map(|g| g.total_allocated_bytes);
            sample.reserved = gpu.as_ref().map(|g| g.total_reserved_bytes);
            sample.peak = sample.peak.max(sample.allocated);
        }
    }

    pub(super) fn mcp_diagnostics(&mut self, a: &J) -> Result<ToolResult, String> {
        let action = a
            .get("action")
            .map_or(Some("report"), J::as_str)
            .ok_or("invalid action")?;
        let d = &mut self.mcp.diagnostics;
        let s = d
            .current
            .as_mut()
            .ok_or("Start Play or Run with MCP Read enabled to collect frames")?;
        let after = s.report();
        let mut report = json!({"active":d.active,"after":after});
        match action {
            "baseline" if s.intervals == 0 => return Err("No drawn frame intervals yet".into()),
            "baseline" => {
                d.baseline = Some(after);
                report["baseline_saved"] = json!(true);
            }
            "report" => {
                if let Some(before) = &d.baseline {
                    report["before"] = before.clone();
                    report["delta"] = delta(before, &after);
                    report["same_title_and_mode"] =
                        json!(before["title"] == after["title"] && before["mode"] == after["mode"]);
                }
            }
            "reset" if d.active => (),
            "reset" => return Err("Reset requires an active Play or Run session".into()),
            _ => return Err("action must be report, baseline or reset".into()),
        }
        if d.active && action != "report" {
            *s = Sample {
                title: s.title.clone(),
                mode: s.mode,
                output_from: self.mcp.output.next,
                ..Default::default()
            };
            report["new_window_started"] = json!(true);
        }
        Ok(ToolResult::structured(report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_ticks_do_not_count_and_percentiles_are_bounded() {
        let mut s = Sample::default();
        let t = Instant::now();
        assert!(s.report()["fps"].is_null());
        for i in 0..=700 {
            s.draw(i, t + Duration::from_millis(i * 20));
            s.draw(i, t + Duration::from_millis(i * 20 + 2));
        }
        let b = s.report();
        assert_eq!(b["intervals"], 700);
        assert_eq!(b["percentile_intervals"], FRAME_HISTORY);
        assert_eq!(b["fps"], 50.);
        assert_eq!(b["p95_frame_ms"], 20.);
        let d = delta(&b, &json!({"fps":60,"p95_frame_ms":17,"gpu_allocated_bytes":500}));
        assert_eq!(d["fps"], 10.);
        assert_eq!(d["p95_frame_ms"], -3.);
        assert_eq!(d["gpu_allocated_bytes"], J::Null);
    }

    #[test]
    fn errors_are_scoped_to_window_and_only_counted_once() {
        let mut output = OutputMirror::default();
        let lines: Vec<_> = (0..25)
            .map(|_| LogLine {
                level: rustudio_core::log::Level::Error,
                at: "time".into(),
                text: "[Server] Workspace.Probe:3: failed".into(),
            })
            .collect();
        output.sync(&lines, 0);
        let mut sample = Sample {
            output_from: 5,
            ..Default::default()
        };
        sample.output(&output);
        sample.output(&output);
        assert_eq!(sample.errors, 20);
        assert_eq!(sample.script_errors, 20);
        assert_eq!(sample.examples.len(), ERROR_EXAMPLES);
        assert_eq!(sample.examples[0]["line"], 3);
    }
}
