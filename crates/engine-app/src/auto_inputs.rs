//! Scripted synthetic key state for the REAL play window (`--auto-inputs
//! <file.jsonl>`): each line sets the key state starting at a fixed step.
//!
//! JSONL, one object per line (extra keys ignored):
//! `{"step": 12, "forward": true, "jump": false, "grab": false, "throw": false}`
//! - `step` is the 1-based fixed-step counter of the play session (the first
//!   fixed step after start / restart is step 1). A line's state holds until
//!   the next line's step; steps before the first line use empty input.
//! - Duplicate steps: the later line wins. Blank lines and `#` comments are
//!   ignored.
//!
//! The play window turns each step's flags into the same `held` egui keys +
//! `InputLatch` edges used by real keyboard input, so it exercises the real
//! `GameSession` path (not a headless harness).

use std::path::Path;

use serde::Deserialize;

/// Synthetic key state for one fixed step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct AutoInput {
    #[serde(default)]
    pub left: bool,
    #[serde(default)]
    pub right: bool,
    #[serde(default)]
    pub forward: bool,
    #[serde(default)]
    pub back: bool,
    #[serde(default)]
    pub jump: bool,
    #[serde(default)]
    pub grab: bool,
    #[serde(default)]
    pub throw: bool,
    #[serde(default)]
    pub run: bool,
}

impl AutoInput {
    pub fn any(&self) -> bool {
        self.left
            || self.right
            || self.forward
            || self.back
            || self.jump
            || self.grab
            || self.throw
            || self.run
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
struct AutoInputLine {
    step: u64,
    #[serde(flatten)]
    input: AutoInput,
}

/// Parsed auto-input script (sorted `(step, state)` entries).
#[derive(Clone, Debug, Default)]
pub struct AutoInputScript {
    lines: Vec<(u64, AutoInput)>,
    source: String,
}

impl AutoInputScript {
    /// Parse JSONL text into a script. `step` must be >= 1.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines: Vec<(u64, AutoInput)> = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parsed: AutoInputLine =
                serde_json::from_str(line).map_err(|e| format!("line {}: {e}", i + 1))?;
            if parsed.step == 0 {
                return Err(format!("line {}: step must be >= 1", i + 1));
            }
            if let Some(slot) = lines.iter_mut().find(|(s, _)| *s == parsed.step) {
                slot.1 = parsed.input;
            } else {
                lines.push((parsed.step, parsed.input));
            }
        }
        lines.sort_by_key(|(s, _)| *s);
        Ok(Self {
            lines,
            source: "<inline>".to_owned(),
        })
    }

    /// Load a JSONL script from disk.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut script = Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        script.source = path.display().to_string();
        Ok(script)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Synthetic key state at 1-based fixed step `step` (last entry <= step).
    pub fn input_at(&self, step: u64) -> AutoInput {
        match self.lines.iter().rev().find(|(s, _)| *s <= step) {
            Some((_, input)) => *input,
            None => AutoInput::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_script_holds_state_by_step_and_overrides_duplicates() {
        let text = "\
# walk forward, then jump, then grab+strafe
{\"step\": 1, \"forward\": true}
{\"step\": 30, \"forward\": true, \"jump\": true}
{\"step\": 31, \"forward\": true}

{\"step\": 40, \"grab\": true, \"right\": true}
{\"step\": 40, \"left\": true, \"grab\": true}
";
        let s = AutoInputScript::parse(text).expect("valid script");
        assert_eq!(s.len(), 4, "duplicate step merges");
        assert!(!s.input_at(0).any(), "step 0 (before start) empty");
        assert!(s.input_at(1).forward && !s.input_at(1).jump);
        assert!(s.input_at(29).forward);
        let j = s.input_at(30);
        assert!(j.forward && j.jump);
        assert!(s.input_at(31).forward && !s.input_at(31).jump);
        let g = s.input_at(40);
        assert!(g.left && g.grab && !g.right, "later duplicate line wins (replaces state)");
        assert!(s.input_at(1000).left && s.input_at(1000).grab);
    }

    #[test]
    fn parse_rejects_bad_lines_and_step_zero() {
        assert!(AutoInputScript::parse("not json").is_err());
        assert!(AutoInputScript::parse("{\"step\": 0, \"forward\": true}").is_err());
        assert!(AutoInputScript::parse("{\"step\": \"x\"}").is_err());
        let empty = AutoInputScript::parse("\n# comment\n").unwrap();
        assert!(empty.is_empty());
        assert!(!empty.input_at(5).any());
    }

    #[test]
    fn all_fields_default_false_and_parse_when_present() {
        let s = AutoInputScript::parse(
            "{\"step\": 2, \"left\": true, \"right\": true, \"forward\": true, \"back\": true, \"jump\": true, \"grab\": true, \"throw\": true}",
        )
        .unwrap();
        let i = s.input_at(2);
        assert!(i.left && i.right && i.forward && i.back && i.jump && i.grab && i.throw);
        let s = AutoInputScript::parse("{\"step\": 3}").unwrap();
        assert_eq!(s.input_at(3), AutoInput::default());
    }
}
