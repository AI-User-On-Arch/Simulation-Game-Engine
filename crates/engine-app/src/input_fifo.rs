//! FIFO command input for the REAL play window (`--input-fifo <path>` or env
//! `ENGINE_PLAY_INPUT_FIFO`), used by workers/tests when real key injection
//! (wtype) cannot reach the private sway session (seat capabilities = 0).
//!
//! External tools write one command per line to the FIFO:
//!   press <key>     hold a key down (same held-key set as physical keys)
//!   release <key>   release it
//!   key <key>       tap: press edge this frame, auto-release next frame
//! Keys use the config/key names (`w a s d space e 5 r escape f1 ...`).
//! Commands feed the same `InputLatch` + `GameSession` path as physical keys;
//! the FIFO is optional/debug and never shown in the HUD.

use std::collections::BTreeSet;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

use eframe::egui::Key;
use engine_game::ControlsConfig;

use crate::game_mode::egui_key_from_name;

/// One parsed FIFO command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FifoCommand {
    Press(Key),
    Release(Key),
    Tap(Key),
}

/// Key names accepted by the FIFO: config names plus common aliases.
pub fn parse_fifo_key(name: &str) -> Option<Key> {
    let n = name.trim().to_ascii_lowercase();
    match n.as_str() {
        "space" | " " => return Some(Key::Space),
        "esc" | "escape" => return Some(Key::Escape),
        "enter" | "return" => return Some(Key::Enter),
        "tab" => return Some(Key::Tab),
        "up" => return Some(Key::ArrowUp),
        "down" => return Some(Key::ArrowDown),
        "left" => return Some(Key::ArrowLeft),
        "right" => return Some(Key::ArrowRight),
        "f1" => return Some(Key::F1),
        "shift" | "shiftleft" => return Some(Key::ShiftLeft),
        "shiftright" => return Some(Key::ShiftRight),
        _ => {}
    }
    // Letters, digits and config-style names ("KeyW", "Digit5", ...).
    if n.len() == 1 {
        return egui_key_from_name(&n);
    }
    egui_key_from_name(name.trim())
        .or_else(|| {
            // "keyw" / "keye" style lowercase config names.
            let cap = format!("Key{}", n.trim_start_matches("key").to_ascii_uppercase());
            egui_key_from_name(&cap)
        })
}

/// Parse one line. `Ok(None)` = blank/comment line; `Err` = invalid line.
pub fn parse_command(line: &str) -> Result<Option<FifoCommand>, String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let key_name = parts
        .next()
        .ok_or_else(|| format!("missing key in '{line}'"))?;
    if parts.next().is_some() {
        return Err(format!("trailing tokens in '{line}'"));
    }
    let key =
        parse_fifo_key(key_name).ok_or_else(|| format!("unknown key '{key_name}' in '{line}'"))?;
    match cmd.as_str() {
        "press" | "down" => Ok(Some(FifoCommand::Press(key))),
        "release" | "up" => Ok(Some(FifoCommand::Release(key))),
        "key" | "tap" => Ok(Some(FifoCommand::Tap(key))),
        _ => Err(format!("unknown command '{cmd}' in '{line}'")),
    }
}

/// Non-blocking FIFO reader with partial-line buffering and once-only logging
/// of invalid lines. Also usable without a real file (`feed_bytes`) in tests.
pub struct InputFifo {
    path: Option<PathBuf>,
    file: Option<std::fs::File>,
    pending: Vec<u8>,
    invalid_logged: BTreeSet<String>,
    open_error_logged: bool,
}

impl InputFifo {
    /// Open the FIFO at `path` (or env `ENGINE_PLAY_INPUT_FIFO`); creates the
    /// FIFO node with `mkfifo` if missing. Disabled (no-op) on any failure.
    pub fn open(path: Option<PathBuf>) -> Self {
        let path = path.or_else(|| {
            std::env::var("ENGINE_PLAY_INPUT_FIFO")
                .ok()
                .filter(|p| !p.trim().is_empty())
                .map(PathBuf::from)
        });
        let mut fifo = Self::disabled();
        let Some(path) = path else { return fifo };
        if !path.exists() {
            let status = std::process::Command::new("mkfifo")
                .arg(&path)
                .status();
            if !status.map(|s| s.success()).unwrap_or(false) {
                eprintln!("[input-fifo] failed to create {} (mkfifo)", path.display());
                return fifo;
            }
        }
        // O_NONBLOCK = 0x800 on Linux: open succeeds without a writer and
        // reads return WouldBlock when empty instead of blocking the frame.
        match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x800)
            .open(&path)
        {
            Ok(file) => {
                eprintln!("[input-fifo] listening on {}", path.display());
                fifo.path = Some(path);
                fifo.file = Some(file);
            }
            Err(e) => eprintln!("[input-fifo] open {} failed: {e}", path.display()),
        }
        fifo
    }

    pub fn disabled() -> Self {
        Self {
            path: None,
            file: None,
            pending: Vec::new(),
            invalid_logged: BTreeSet::new(),
            open_error_logged: false,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.file.is_some()
    }

    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    pub fn invalid_logged_count(&self) -> usize {
        self.invalid_logged.len()
    }

    /// Read all bytes currently available (non-blocking) and parse complete
    /// lines into commands. Tolerates writer open/close and partial lines.
    pub fn poll(&mut self) -> Vec<FifoCommand> {
        let Some(file) = self.file.as_mut() else {
            return Vec::new();
        };
        let mut buf = [0u8; 4096];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break, // no writer / no data right now
                Ok(n) => self.pending.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    if !self.open_error_logged {
                        self.open_error_logged = true;
                        eprintln!("[input-fifo] read error: {e}");
                    }
                    break;
                }
            }
        }
        self.extract_lines()
    }

    /// Feed raw bytes without a file (tests): buffers partial lines exactly
    /// like the FIFO reader.
    pub fn feed_bytes(&mut self, bytes: &[u8]) -> Vec<FifoCommand> {
        self.pending.extend_from_slice(bytes);
        self.extract_lines()
    }

    fn extract_lines(&mut self) -> Vec<FifoCommand> {
        let mut out = Vec::new();
        while let Some(pos) = self.pending.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.pending.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw[..raw.len().saturating_sub(1)])
                .trim_end_matches('\r')
                .to_owned();
            match parse_command(&line) {
                Ok(Some(cmd)) => out.push(cmd),
                Ok(None) => {}
                Err(err) => {
                    // Invalid lines are ignored and logged only once per text.
                    let key = line.trim().to_owned();
                    if self.invalid_logged.insert(key) {
                        eprintln!("[input-fifo] ignored invalid line: {err}");
                    }
                }
            }
        }
        out
    }
}

/// Held keys + one-frame press edges built from FIFO commands, merged with
/// physical keys by the play window (same `InputLatch`/`GameSession` path).
#[derive(Default)]
pub struct FifoKeys {
    held: BTreeSet<Key>,
    release_next: Vec<Key>,
    pressed_this_frame: Vec<Key>,
    pub jump_pressed: bool,
    pub grab_pressed: bool,
    pub throw_pressed: bool,
}

impl FifoKeys {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start a frame: release previous-frame taps and clear press edges.
    pub fn begin_frame(&mut self) {
        for k in self.release_next.drain(..) {
            self.held.remove(&k);
        }
        self.pressed_this_frame.clear();
        self.jump_pressed = false;
        self.grab_pressed = false;
        self.throw_pressed = false;
    }

    /// Apply one command with the session's control bindings (edges for
    /// jump/grab/throw mirror `key_pressed` on physical keys).
    pub fn apply(&mut self, cmd: FifoCommand, controls: &ControlsConfig) {
        let (key, pressed, tap) = match cmd {
            FifoCommand::Press(k) => (k, true, false),
            FifoCommand::Release(k) => (k, false, false),
            FifoCommand::Tap(k) => (k, true, true),
        };
        if pressed {
            self.held.insert(key);
            self.pressed_this_frame.push(key);
            if Some(key) == egui_key_from_name(&controls.keys.jump) {
                self.jump_pressed = true;
            }
            if Some(key) == egui_key_from_name(&controls.grab_key) {
                self.grab_pressed = true;
            }
            if Some(key) == egui_key_from_name(&controls.throw_key) {
                self.throw_pressed = true;
            }
        } else {
            self.held.remove(&key);
        }
        if tap {
            self.release_next.push(key);
        }
    }

    pub fn held_keys(&self) -> impl Iterator<Item = Key> + '_ {
        self.held.iter().copied()
    }

    pub fn was_pressed(&self, key: Key) -> bool {
        self.pressed_this_frame.contains(&key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play_window::InputLatch;

    #[test]
    fn parser_handles_press_release_tap_and_rejects_bad_lines() {
        assert_eq!(parse_command("press w").unwrap(), Some(FifoCommand::Press(Key::W)));
        assert_eq!(parse_command("  RELEASE   W  ").unwrap(), Some(FifoCommand::Release(Key::W)));
        assert_eq!(parse_command("key space").unwrap(), Some(FifoCommand::Tap(Key::Space)));
        assert_eq!(parse_command("key e").unwrap(), Some(FifoCommand::Tap(Key::E)));
        assert_eq!(parse_command("key 5").unwrap(), Some(FifoCommand::Tap(Key::Num5)));
        assert_eq!(parse_command("press f1").unwrap(), Some(FifoCommand::Press(Key::F1)));
        assert_eq!(parse_command("key escape").unwrap(), Some(FifoCommand::Tap(Key::Escape)));
        assert_eq!(parse_command("press KeyW").unwrap(), Some(FifoCommand::Press(Key::W)));
        assert_eq!(parse_command("release r").unwrap(), Some(FifoCommand::Release(Key::R)));
        assert_eq!(parse_command("").unwrap(), None);
        assert_eq!(parse_command("   # comment").unwrap(), None);
        assert!(parse_command("press").is_err());
        assert!(parse_command("press nosuchkey").is_err());
        assert!(parse_command("hold w").is_err());
        assert!(parse_command("press w extra").is_err());
    }

    #[test]
    fn feed_buffers_partial_lines_and_logs_invalid_once() {
        let mut fifo = InputFifo::disabled();
        // Partial line across two writes.
        assert!(fifo.feed_bytes(b"press ").is_empty());
        assert_eq!(fifo.feed_bytes(b"w\nrelease w\n").len(), 2);
        assert!(fifo.feed_bytes(b"key spa").is_empty());
        assert_eq!(fifo.feed_bytes(b"ce\n").len(), 1);
        // CRLF tolerated; comments/blank ignored.
        assert_eq!(fifo.feed_bytes(b"press a\r\n\r\n# hi\nrelease a\n").len(), 2);
        // Invalid lines are ignored and logged once per unique text.
        assert!(fifo.feed_bytes(b"bogus w\nbogus w\npress zz\n").is_empty());
        assert_eq!(fifo.invalid_logged_count(), 2);
        assert!(fifo.feed_bytes(b"bogus w\n").is_empty());
        assert_eq!(fifo.invalid_logged_count(), 2, "duplicate invalid line logged once");
    }

    #[test]
    fn fifo_keys_merge_into_latch_like_physical_keys() {
        let keys = ControlsConfig::default();
        let mut fk = FifoKeys::new();
        let mut latch = InputLatch::new();
        let held_vec = |fk: &FifoKeys| fk.held_keys().collect::<Vec<_>>();

        // press w -> held W -> forward true.
        fk.begin_frame();
        fk.apply(FifoCommand::Press(Key::W), &keys);
        let i = latch.step_input(&keys, &held_vec(&fk), 0.0);
        assert!(i.forward && !i.jump);
        latch.consume_edges();
        // Still held on next frame; release stops it.
        fk.begin_frame();
        let i = latch.step_input(&keys, &held_vec(&fk), 0.0);
        assert!(i.forward);
        fk.apply(FifoCommand::Release(Key::W), &keys);
        let i = latch.step_input(&keys, &held_vec(&fk), 0.0);
        assert!(!i.forward);

        // key space: tap = jump edge + held this frame; auto-released next frame.
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::Space), &keys);
        assert!(fk.jump_pressed && fk.was_pressed(Key::Space));
        latch.latch_jump();
        let i = latch.step_input(&keys, &held_vec(&fk), 0.0);
        assert!(i.jump);
        latch.consume_edges();
        fk.begin_frame();
        assert!(!fk.jump_pressed && !fk.was_pressed(Key::Space));
        let i = latch.step_input(&keys, &held_vec(&fk), 0.0);
        assert!(!i.jump, "tap auto-releases next frame");

        // key e -> grab edge, key 5 -> throw edge (edge only, not held).
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::E), &keys);
        fk.apply(FifoCommand::Tap(Key::Num5), &keys);
        assert!(fk.grab_pressed && fk.throw_pressed);
        latch.latch_grab();
        latch.latch_throw();
        let i = latch.step_input(&keys, &held_vec(&fk), 0.0);
        assert!(i.grab && i.throw);
        latch.consume_edges();
        fk.begin_frame();
        let i = latch.step_input(&keys, &held_vec(&fk), 0.0);
        assert!(!i.grab && !i.throw, "grab/throw are edge-only");

        // F1 / R / Escape press edges recorded for overlay/restart/close.
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::F1), &keys);
        assert!(fk.was_pressed(Key::F1));
        fk.begin_frame();
        assert!(!fk.was_pressed(Key::F1));
        // Custom bindings honored.
        let mut custom = ControlsConfig::default();
        custom.keys.jump = "KeyE".into();
        custom.grab_key = "KeyG".into();
        custom.throw_key = "3".into();
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::E), &custom);
        assert!(fk.jump_pressed && !fk.grab_pressed);
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::G), &custom);
        fk.apply(FifoCommand::Tap(Key::Num3), &custom);
        assert!(fk.grab_pressed && fk.throw_pressed);
    }

    #[test]
    fn fifo_keys_drive_headless_game_session_move_jump_grab_carry_throw() {
        use engine_core::Scenario;
        use engine_game::GameSession;
        use std::path::PathBuf;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut sc = Scenario::load(root.join("scenarios/game_demo.toml")).expect("game_demo");
        // Layout-independent FIFO route: place spawn/crate in an open patch
        // (x=-8..-7.6, z=-5..-2.2) matching the route offsets below.
        let py = sc.entities[0].position[1];
        let cy = sc.entities.get(3).map(|e| e.position[1]).unwrap_or(py);
        sc.entities[0].position = [-8.0, py, -5.0];
        if let Some(c) = sc.entities.get_mut(3) {
            c.position = [-7.6, cy, -2.2];
        }
        let sidecar = root.join("scenarios/game_demo.game.toml");
        let mut session = GameSession::load(&sidecar, &sc).expect("session");
        let mut sim = sc.build().expect("sim");
        let controls = session.controls().clone();
        let yaw = 0.65; // play-window frame_scenario camera yaw
        let mut fk = FifoKeys::new();
        let mut latch = InputLatch::new();
        let step = |fk: &mut FifoKeys, latch: &mut InputLatch, session: &mut GameSession, sim: &mut engine_core::Simulation| {
            let held: Vec<Key> = fk.held_keys().collect();
            let input = latch.step_input(&controls, &held, yaw);
            session.advance(sim, input).expect("advance");
            latch.consume_edges();
        };
        let pos = |sim: &engine_core::Simulation| {
            let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            (p.position, p.velocity)
        };
        // Settle onto the floor (spawn is slightly above it).
        for _ in 0..30 {
            fk.begin_frame();
            step(&mut fk, &mut latch, &mut session, &mut sim);
        }
        let p0 = pos(&sim).0;
        // tap space -> real jump (upward velocity + lifted y).
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::Space), &controls);
        assert!(fk.jump_pressed);
        latch.latch_jump();
        step(&mut fk, &mut latch, &mut session, &mut sim);
        let (p1, v1) = pos(&sim);
        assert!(v1[1] > 1.0 && p1[1] > p0[1], "tap space jumps: vy {} y {}", v1[1], p1[1]);
        // Land.
        for _ in 0..70 {
            fk.begin_frame();
            step(&mut fk, &mut latch, &mut session, &mut sim);
        }
        // press w + release w: moves diagonally (-X,-Z at yaw 0.65).
        let p_start = pos(&sim).0;
        fk.begin_frame();
        fk.apply(FifoCommand::Press(Key::W), &controls);
        for _ in 0..20 {
            step(&mut fk, &mut latch, &mut session, &mut sim);
            fk.begin_frame();
        }
        let p_w = pos(&sim).0;
        assert!(p_w[2] < p_start[2] - 0.2 && p_w[0] < p_start[0] - 0.2, "press w moves: {p_start:?} -> {p_w:?}");
        fk.apply(FifoCommand::Release(Key::W), &controls);
        step(&mut fk, &mut latch, &mut session, &mut sim);
        for _ in 0..4 {
            fk.begin_frame();
            step(&mut fk, &mut latch, &mut session, &mut sim);
        }
        let v_stop = pos(&sim).1;
        assert!(v_stop[0].abs() < 1e-3 && v_stop[2].abs() < 1e-3, "release w stops: {v_stop:?}");

        // Fresh session: walk +Z (S+A at yaw 0.65) to the crate at
        // (-2.6, -0.2) side, tap e to grab, hold W+D (-Z) to carry-run, tap 5
        // to throw.
        let mut session = GameSession::load(&sidecar, &sc).expect("session 2");
        let mut sim = sc.build().expect("sim 2");
        let mut fk = FifoKeys::new();
        let mut latch = InputLatch::new();
        for _ in 0..30 {
            fk.begin_frame();
            step(&mut fk, &mut latch, &mut session, &mut sim);
        }
        fk.apply(FifoCommand::Press(Key::S), &controls);
        fk.apply(FifoCommand::Press(Key::A), &controls);
        for _ in 0..73 {
            step(&mut fk, &mut latch, &mut session, &mut sim);
            fk.begin_frame();
        }
        fk.apply(FifoCommand::Release(Key::S), &controls);
        fk.apply(FifoCommand::Release(Key::A), &controls);
        step(&mut fk, &mut latch, &mut session, &mut sim);
        let p_crate = pos(&sim).0;
        assert!((p_crate[0] + 8.0).abs() < 0.2 && (p_crate[2] + 2.68).abs() < 0.2, "at crate side: {p_crate:?}");
        assert!(!session.is_carrying());
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::E), &controls);
        assert!(fk.grab_pressed);
        latch.latch_grab();
        step(&mut fk, &mut latch, &mut session, &mut sim);
        assert!(session.is_carrying(), "tap e grabs the crate");
        fk.begin_frame();
        fk.apply(FifoCommand::Press(Key::W), &controls);
        fk.apply(FifoCommand::Press(Key::D), &controls);
        let before = pos(&sim).0;
        for _ in 0..12 {
            step(&mut fk, &mut latch, &mut session, &mut sim);
            fk.begin_frame();
        }
        let moved = pos(&sim).0;
        assert!(moved[2] < before[2] - 0.2 && session.is_carrying(), "carry-run moving: {before:?} -> {moved:?}");
        fk.apply(FifoCommand::Release(Key::W), &controls);
        fk.apply(FifoCommand::Release(Key::D), &controls);
        step(&mut fk, &mut latch, &mut session, &mut sim);
        fk.begin_frame();
        fk.apply(FifoCommand::Tap(Key::Num5), &controls);
        assert!(fk.throw_pressed);
        latch.latch_throw();
        step(&mut fk, &mut latch, &mut session, &mut sim);
        assert!(!session.is_carrying(), "tap 5 throws the carried crate");
    }
}
