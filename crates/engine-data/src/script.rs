//! Action script format for recorded runs (RL-style action streams).
//!
//! JSONL, one entry per line; blank lines and `#` comment lines are ignored:
//! ```json
//! {"step": 0, "action": {"kind": "impulse", "entity": 0, "delta": [0.5, 0.0, 0.0]}}
//! {"step": 10, "action": {"kind": "set_speed", "entity": 1, "speed": 2.0}}
//! ```
//! `step` is the fixed step index at which the action is applied *before* that
//! step executes (step 0 = before the first step). Entries at the same step are
//! applied in file order.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::DataError;
use crate::record::ActionRecord;

/// One scheduled action entry in a script.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionScriptEntry {
    pub step: u64,
    pub action: ActionRecord,
}

/// Parse an action script from JSONL text, validating line syntax and action
/// fields (axis, finite values). Errors name the 1-based line number.
pub fn parse_action_script(source: &str) -> Result<Vec<ActionScriptEntry>, DataError> {
    let mut out = Vec::new();
    for (i, line) in source.lines().enumerate() {
        let line_no = i + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let entry: ActionScriptEntry = serde_json::from_str(trimmed)
            .map_err(|e| DataError::new(format!("action script line {line_no}: {e}")))?;
        entry
            .action
            .to_entity_action()
            .map_err(|e| DataError::new(format!("action script line {line_no}: {e}")))?;
        out.push(entry);
    }
    Ok(out)
}

/// Load and parse an action script file from disk.
pub fn load_action_script(path: impl AsRef<Path>) -> Result<Vec<ActionScriptEntry>, DataError> {
    let path = path.as_ref();
    let source = std::fs::read_to_string(path).map_err(|e| {
        DataError::new(format!("cannot read action script {}: {e}", path.display()))
    })?;
    parse_action_script(&source).map_err(|e| {
        DataError::new(format!("{}: {}", path.display(), e.message))
    })
}

/// Deterministic FNV-1a 64 hash (16 hex) of a parsed script (canonical JSON).
pub fn action_script_hash(entries: &[ActionScriptEntry]) -> Result<String, DataError> {
    let text = serde_json::to_string(entries)?;
    Ok(crate::recorder::hex64(crate::recorder::fnv1a64(text.as_bytes())))
}
