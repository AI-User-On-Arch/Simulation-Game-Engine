//! Clean game play window (`--play <scenario.toml>`): full-window viewport +
//! grid/shapes/goal wireframe + minimal HUD. Game input (WASD/Space defaults,
//! configured keys) drives the controlled entity through `engine-game`'s
//! continuous control each fixed step. Starts running; R restarts; Esc (or the
//! window close button) quits. No editor panels, outliner or data mode.

use std::path::PathBuf;

use eframe::egui;
use egui::RichText;
use engine_core::{Scenario, Simulation};
use engine_game::{ControlsConfig, GameStatus};
use engine_render::{
    Camera, SceneFrame, ViewMode, horizontal_speed, run_phase_from_distance, smooth_yaw_deg,
    yaw_from_xz_dir,
};

use crate::game_mode::{
    camera_relative_desired_dir, camera_relative_game_input_controls, control_binding_rows,
    egui_key_from_name, game_hud_line, game_input_from_controls, load_game_runtime,
    play_controls_note, GameRuntime,
};
use crate::{style, BORDER, MUTED, PANEL, PURPLE_SOFT, TEXT, YELLOW};

/// Latches a jump key-down event so a tap shorter than one fixed step is not
/// lost: `step_input` forces `jump = true` for the next applied fixed step
/// even if the key was already released; the latch is cleared once consumed.
/// Held jump still relies on engine-game's rising-edge semantics (holding
/// produces the latch on the first step only, then held input keeps jump true
/// without re-triggering).
#[derive(Clone, Debug, Default)]
pub struct InputLatch {
    pending_jump: bool,
    pending_grab: bool,
    pending_throw: bool,
}

impl InputLatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a jump key-down event (edge) for the upcoming fixed step.
    pub fn latch_jump(&mut self) {
        self.pending_jump = true;
    }

    /// Record a grab/place key-down event (edge, one step only).
    pub fn latch_grab(&mut self) {
        self.pending_grab = true;
    }

    /// Record a launch/throw key-down event (edge, one step only).
    pub fn latch_throw(&mut self) {
        self.pending_throw = true;
    }

    #[allow(dead_code)]
    pub fn pending_jump(&self) -> bool {
        self.pending_jump
    }

    #[allow(dead_code)]
    pub fn pending_grab(&self) -> bool {
        self.pending_grab
    }

    #[allow(dead_code)]
    pub fn pending_throw(&self) -> bool {
        self.pending_throw
    }

    /// Clear the jump latch after it has been applied to a fixed step.
    #[allow(dead_code)]
    pub fn consume_jump(&mut self) {
        self.pending_jump = false;
    }

    /// Clear all edge latches after they were applied to a fixed step.
    pub fn consume_edges(&mut self) {
        self.pending_jump = false;
        self.pending_grab = false;
        self.pending_throw = false;
    }

    /// Build this step's input from all held keys plus any latched edges,
    /// mapped camera-relative for the current camera yaw. Grab/throw are edge
    /// flags only (held key does not repeat them).
    pub fn step_input(
        &self,
        controls: &ControlsConfig,
        held: &[egui::Key],
        camera_yaw: f32,
    ) -> engine_game::GameInput {
        let mut input = camera_relative_game_input_controls(
            controls,
            held.iter().copied(),
            camera_yaw,
        );
        if self.pending_jump {
            input.jump = true;
        }
        input.grab = self.pending_grab;
        input.throw = self.pending_throw;
        input
    }
}

pub const PLAY_WINDOW_TITLE: &str = "Graphical_Simulation — game";
/// Unsupported gaps up to this long are treated as stair/ramp contact
/// continuity (a 0.2 m step drop lasts ~0.2 s), never as an airborne Jump.
pub const STEP_DROP_GRACE: f32 = 0.25;
/// Falling faster than this is a real fall (ledge / big drop) -> Jump clip.
pub const FALL_VY_CUTOFF: f32 = -2.2;
/// Upward velocity above which a supported character is still rising from a
/// jump (so support contact during takeoff does not clear the jump).
pub const JUMP_RISE_VY: f32 = 0.2;
/// Slow upward velocity band pushed by stair/ramp edge resolution: while the
/// physics lifts the body over a step, `is_supported` is false for many frames
/// but this is climbing, not a jump or a fall.
pub const CLIMB_MIN_VY: f32 = 0.05;
pub const CLIMB_MAX_VY: f32 = 2.0;

/// Grounded/jump state for the play window, feeding the character state
/// machine: a jump press switches to Jump immediately (frame 0) and stays
/// until landing; stair/ramp step-ups and small step drops stay grounded
/// (Run/Idle) so only real falls (fast descent / long gap) show Jump.
#[derive(Clone, Copy, Debug)]
pub struct GroundState {
    pub grounded: bool,
    pub jumping: bool,
    /// Time since the last supported / climbing frame (seconds).
    pub air_time: f32,
}

impl Default for GroundState {
    fn default() -> Self {
        Self {
            grounded: true,
            jumping: false,
            air_time: 0.0,
        }
    }
}

impl GroundState {
    /// Jump key edge: switch to the Jump clip immediately when on the ground
    /// (or within the step-drop grace window).
    pub fn press_jump(&mut self) {
        if self.grounded {
            self.jumping = true;
        }
    }

    /// Advance with this frame's support test and vertical velocity. Returns
    /// grounded-with-tolerance (true during short support gaps and while
    /// rising from a jump; the Jump clip is chosen via `jumping`).
    pub fn update(
        &mut self,
        supported: bool,
        vertical_velocity: f32,
        dt: f32,
        steps: u32,
    ) -> bool {
        if supported {
            self.air_time = 0.0;
            // Landing: clear the jump once a fixed step ran and we are no
            // longer rising (a step that just applied the impulse has vy > 0).
            if self.jumping && steps > 0 && vertical_velocity <= JUMP_RISE_VY {
                self.jumping = false;
            }
            self.grounded = true;
        } else if !self.jumping
            && vertical_velocity > CLIMB_MIN_VY
            && vertical_velocity < CLIMB_MAX_VY
        {
            // Rising over a stair/ramp edge: the solver lifts the body between
            // contact frames. Treat as grounded (Run/Idle), never Jump.
            self.air_time = 0.0;
            self.grounded = true;
        } else {
            self.air_time += dt;
            // Small step drops stay in the run cycle; a fast fall or a long
            // unsupported gap is a real fall and switches to the Jump clip.
            self.grounded = vertical_velocity >= FALL_VY_CUTOFF
                && self.air_time <= STEP_DROP_GRACE;
        }
        self.grounded
    }
}

/// F1 toggles the controls overlay.
pub fn controls_after_f1(open: bool) -> bool {
    !open
}

/// Esc closes an open controls overlay first; otherwise closes the window.
/// Returns `(controls_open, close_window)`.
pub fn controls_after_esc(open: bool) -> (bool, bool) {
    if open {
        (false, false)
    } else {
        (false, true)
    }
}

struct PlayWindowApp {
    scenario: Scenario,
    save_path: Option<PathBuf>,
    sim: Simulation,
    runtime: GameRuntime,
    camera: Camera,
    accumulator: f32,
    input_latch: InputLatch,
    /// Last non-zero desired movement direction (XZ), so stopping keeps facing
    /// and collisions/bounces never flip the character.
    last_desired_dir: [f32; 2],
    facing_yaw_deg: f32,
    /// Grounded/jump state (step/climb tolerance, explicit jump until landing).
    ground: GroundState,
    /// Stair footprints from the scenario (stairs_up / stairs_down detection).
    stair_footprints: Vec<crate::stairs::StairFootprint>,
    /// Scripted synthetic inputs (`--auto-inputs`); drives the same latch/session
    /// path as real keys, keyed by fixed step.
    auto_inputs: Option<crate::auto_inputs::AutoInputScript>,
    /// Fixed steps advanced since start/restart (1-based auto-input step = +1).
    auto_step: u64,
    /// Previous auto-input state (for rising-edge latch of jump/grab/throw).
    auto_prev: crate::auto_inputs::AutoInput,
    /// Hidden test hook: stop advancing at this 1-based fixed step (screenshots).
    freeze_step: Option<u64>,
    /// Hidden test hook: log state/position transitions to stderr.
    trace: bool,
    /// Last traced state (to print transitions only).
    trace_last: Option<String>,
    /// Optional FIFO command input (`--input-fifo` / `ENGINE_PLAY_INPUT_FIFO`).
    input_fifo: crate::input_fifo::InputFifo,
    /// Held keys / press edges from FIFO commands (merged with physical keys).
    fifo_keys: crate::input_fifo::FifoKeys,
    run_distance: f32,
    /// Controls overlay (F1); closes before Esc closes the window.
    controls_open: bool,
    /// Local carried-box flag for the carry/grab animation selection.
    carrying: bool,
    /// Own continuous phase clocks for the stair clips (seconds, wrapped).
    stairs_up_time: f32,
    stairs_down_time: f32,
    /// Latched swing directions for open doors (visual continuity).
    door_swing: crate::DoorSwingMemory,
    render_state: Option<egui_wgpu::RenderState>,
}

/// Decide whether the stair state applies this frame. Explicit jump presses
/// always win (`None`). Normal grounded/step-drop frames use the candidate
/// from `stair_motion_at`; during a fast descent inside the stair footprint
/// (where step drops can exceed the 0.5 s airtime grace at speed) a Down
/// candidate keeps StairsDown — leaving the footprint makes the candidate
/// `None` again, so real ledge falls still show Jump.
pub fn stair_dir_decision(
    candidate: Option<engine_render::StairsDir>,
    jumping: bool,
    grounded: bool,
    air_time: f32,
    vertical_velocity: f32,
) -> Option<engine_render::StairsDir> {
    if jumping {
        return None;
    }
    if grounded || (air_time <= 0.5 && vertical_velocity > -3.5) {
        return candidate;
    }
    if candidate == Some(engine_render::StairsDir::Down) {
        return candidate;
    }
    None
}

/// Advance the stair clips' own continuous phases by horizontal distance
/// traveled this frame (one loop per stride). Each clip keeps its own clock,
/// independent of the run cycle and of physics support gaps (stair-climb
/// push-ups leave `is_supported` false most ticks): entering StairsUp/Down
/// always starts from that clip's own phase, and re-entry continues it.
pub fn step_stair_phases(
    state: Option<engine_render::CharacterState>,
    distance: f32,
    up_phase: &mut f32,
    down_phase: &mut f32,
    up_duration: f32,
    down_duration: f32,
) {
    use engine_render::CharacterState::{StairsDown, StairsUp};
    match state {
        Some(StairsUp) => {
            *up_phase = engine_render::advance_clip_phase(*up_phase, distance, up_duration);
        }
        Some(StairsDown) => {
            *down_phase =
                engine_render::advance_clip_phase(*down_phase, distance, down_duration);
        }
        _ => {}
    }
}

/// Facing update from desired input (never from velocity): keep last desired
/// direction when no input, target yaw = atan2(dir.x, dir.z), smoothly turn
/// along the shortest arc so W/S/A/D never flip the character on collision.
pub fn update_facing(
    last_dir: [f32; 2],
    current_yaw_deg: f32,
    input: engine_game::GameInput,
    camera_yaw: f32,
    dt: f32,
) -> ([f32; 2], f32) {
    let dir = camera_relative_desired_dir(camera_yaw, input).unwrap_or(last_dir);
    let target = yaw_from_xz_dir(dir);
    (dir, smooth_yaw_deg(current_yaw_deg, target, dt, 14.0))
}

impl PlayWindowApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        scenario: Scenario,
        save_path: Option<PathBuf>,
        controls_open: bool,
        auto_inputs: Option<crate::auto_inputs::AutoInputScript>,
        input_fifo: Option<PathBuf>,
    ) -> Self {
        crate::apply_style(&cc.egui_ctx);
        let sim = scenario.build().unwrap_or_else(|_| {
            Scenario::default()
                .build()
                .expect("empty default scenario builds")
        });
        let runtime = load_game_runtime(save_path.as_deref(), &scenario);
        let mut camera = crate::frame_scenario(&scenario);
        crate::apply_debug_camera_env(&mut camera);
        let stair_footprints = crate::stairs::scenario_stair_footprints(&scenario);
        let freeze_step = std::env::var("ENGINE_PLAY_FREEZE_STEP")
            .ok()
            .and_then(|v| v.parse::<u64>().ok());
        Self {
            scenario,
            save_path,
            sim,
            runtime,
            camera,
            accumulator: 0.0,
            input_latch: InputLatch::new(),
            last_desired_dir: [0.0, 1.0],
            facing_yaw_deg: 0.0,
            ground: GroundState::default(),
            stair_footprints,
            auto_inputs,
            auto_step: 0,
            auto_prev: crate::auto_inputs::AutoInput::default(),
            freeze_step,
            trace: std::env::var("ENGINE_PLAY_TRACE").ok().as_deref() == Some("1"),
            trace_last: None,
            input_fifo: crate::input_fifo::InputFifo::open(input_fifo),
            fifo_keys: crate::input_fifo::FifoKeys::new(),
            run_distance: 0.0,
            controls_open,
            carrying: false,
            stairs_up_time: 0.0,
            stairs_down_time: 0.0,
            door_swing: crate::DoorSwingMemory::default(),
            render_state: cc.wgpu_render_state.clone(),
        }
    }

    fn restart(&mut self) {
        if let Ok(fresh) = self.scenario.build() {
            self.sim = fresh;
        }
        self.accumulator = 0.0;
        self.input_latch = InputLatch::new();
        self.last_desired_dir = [0.0, 1.0];
        self.facing_yaw_deg = 0.0;
        self.ground = GroundState::default();
        self.run_distance = 0.0;
        self.auto_step = 0;
        self.auto_prev = crate::auto_inputs::AutoInput::default();
        self.carrying = false;
        self.stairs_up_time = 0.0;
        self.stairs_down_time = 0.0;
        self.door_swing.clear();
        match &mut self.runtime {
            GameRuntime::Loaded(session) => session.reset(),
            _ => {
                self.runtime = load_game_runtime(self.save_path.as_deref(), &self.scenario);
            }
        }
    }

    fn step_fixed(&mut self, dt: f32, held: &[egui::Key]) -> u32 {
        let fixed = self.sim.config().fixed_dt;
        let max_steps = 16u32;
        self.accumulator += dt;
        let mut steps = 0u32;
        while self.accumulator >= fixed && steps < max_steps {
            // Hidden screenshot/test hook: freeze at a fixed step (state held).
            if self.freeze_step.is_some_and(|f| self.auto_step >= f) {
                self.accumulator = 0.0;
                break;
            }
            // Auto-inputs: synthetic key state for this fixed step (1-based).
            let auto_state = self
                .auto_inputs
                .as_ref()
                .map(|s| s.input_at(self.auto_step + 1));
            if let Some(cur) = auto_state {
                // Rising edges behave like real key-press events.
                if cur.jump && !self.auto_prev.jump {
                    self.ground.press_jump();
                    self.input_latch.latch_jump();
                }
                if cur.grab && !self.auto_prev.grab {
                    self.input_latch.latch_grab();
                }
                if cur.throw && !self.auto_prev.throw {
                    self.input_latch.latch_throw();
                }
            }
            match &mut self.runtime {
                GameRuntime::Loaded(session) => {
                    if session.status() != GameStatus::Running {
                        self.accumulator = 0.0;
                        self.input_latch.consume_edges();
                        self.ground = GroundState::default();
                        break;
                    }
                    let controls = session.controls().clone();
                    let synthetic = auto_state.map(|cur| auto_held_keys(&controls, &cur));
                    let held_step: &[egui::Key] = match &synthetic {
                        Some(keys) => keys.as_slice(),
                        None => held,
                    };
                    let input =
                        self.input_latch
                            .step_input(&controls, held_step, self.camera.yaw);
                    if session.advance(&mut self.sim, input).is_err() {
                        self.accumulator = 0.0;
                        break;
                    }
                    self.input_latch.consume_edges();
                }
                _ => {
                    self.sim.step();
                }
            }
            if let Some(cur) = auto_state {
                self.auto_prev = cur;
            }
            self.auto_step += 1;
            self.accumulator -= fixed;
            steps += 1;
        }
        if self.accumulator > fixed * max_steps as f32 {
            self.accumulator = fixed * max_steps as f32;
        }
        steps
    }
}

impl eframe::App for PlayWindowApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = ctx.input(|i| i.stable_dt).min(0.1);

        let controls_cfg = match &self.runtime {
            GameRuntime::Loaded(session) => Some(session.controls().clone()),
            _ => None,
        };
        let (jump_key, grab_key, throw_key) = match &controls_cfg {
            Some(c) => (
                egui_key_from_name(&c.keys.jump),
                egui_key_from_name(&c.grab_key),
                egui_key_from_name(&c.throw_key),
            ),
            None => (None, None, None),
        };
        // FIFO input: poll commands each frame into the same held-key/edge
        // state as physical keys (used when wtype cannot reach sway-test).
        self.fifo_keys.begin_frame();
        let fifo_cmds = self.input_fifo.poll();
        let default_controls = ControlsConfig::default();
        let fifo_controls = controls_cfg.as_ref().unwrap_or(&default_controls);
        for cmd in fifo_cmds {
            self.fifo_keys.apply(cmd, fifo_controls);
        }
        let (esc, f1, restart, held, jump_pressed, grab_pressed, throw_pressed): (
            bool,
            bool,
            bool,
            Vec<egui::Key>,
            bool,
            bool,
            bool,
        ) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::F1),
                i.key_pressed(egui::Key::R),
                i.keys_down.iter().copied().collect(),
                jump_key.is_some_and(|k| i.key_pressed(k)),
                grab_key.is_some_and(|k| i.key_pressed(k)),
                throw_key.is_some_and(|k| i.key_pressed(k)),
            )
        });
        // Merge FIFO-held keys + edges with physical keyboard input.
        let mut held = held;
        for k in self.fifo_keys.held_keys() {
            if !held.contains(&k) {
                held.push(k);
            }
        }
        let esc = esc || self.fifo_keys.was_pressed(egui::Key::Escape);
        let f1 = f1 || self.fifo_keys.was_pressed(egui::Key::F1);
        let restart = restart || self.fifo_keys.was_pressed(egui::Key::R);
        let jump_pressed = jump_pressed || self.fifo_keys.jump_pressed;
        let grab_pressed = grab_pressed || self.fifo_keys.grab_pressed;
        let throw_pressed = throw_pressed || self.fifo_keys.throw_pressed;
        if f1 {
            self.controls_open = controls_after_f1(self.controls_open);
        }
        if esc {
            let (open, close) = controls_after_esc(self.controls_open);
            self.controls_open = open;
            if close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if restart && !self.controls_open {
            self.restart();
        }
        if jump_pressed {
            self.input_latch.latch_jump();
            self.ground.press_jump();
        }
        if grab_pressed {
            self.input_latch.latch_grab();
        }
        if throw_pressed {
            self.input_latch.latch_throw();
        }

        let steps = self.step_fixed(dt, &held);
        let (target_id, target_controls, session_carrying) = match &self.runtime {
            GameRuntime::Loaded(session) => (
                Some(session.target()),
                Some(session.controls().clone()),
                session.is_carrying(),
            ),
            _ => (None, None, false),
        };
        self.carrying = session_carrying;
        let logical = target_controls
            .as_ref()
            .map(|c| game_input_from_controls(c, held.iter().copied()))
            .unwrap_or(engine_game::GameInput::NONE);
        let (dir, yaw) = update_facing(
            self.last_desired_dir,
            self.facing_yaw_deg,
            logical,
            self.camera.yaw,
            dt,
        );
        self.last_desired_dir = dir;
        self.facing_yaw_deg = yaw;
        let supported = target_id
            .map(|id| self.sim.is_supported(id))
            .unwrap_or(true);
        let vertical_velocity = target_id
            .and_then(|id| self.sim.view().into_iter().find(|p| p.id == id).map(|p| p.velocity[1]))
            .unwrap_or(0.0);
        // Grounded with stair/ramp climb and step-drop tolerance. While
        // frozen at a test step keep the tracked ground state as-is (do not
        // accumulate air time without simulation steps).
        let frozen = self.freeze_step.is_some_and(|f| self.auto_step >= f);
        let grounded = if frozen {
            self.ground.grounded
        } else {
            self.ground.update(supported, vertical_velocity, dt, steps)
        };
        if supported {
            if let Some(id) = target_id {
                if let Some(p) = self.sim.view().into_iter().find(|p| p.id == id) {
                    let h = horizontal_speed(p.velocity);
                    self.run_distance += h * steps as f32 * self.sim.config().fixed_dt;
                }
            }
        }

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::new().fill(crate::BG).inner_margin(egui::Margin::same(0)))
            .show(ui, |ui| {
                let size = ui.available_size();
                let (rect, response) =
                    ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                if rect.width() <= 4.0 || rect.height() <= 4.0 {
                    return;
                }
                let aspect = rect.width() / rect.height();
                if response.dragged_by(egui::PointerButton::Primary) {
                    let delta = response.drag_delta();
                    self.camera.orbit([delta.x, delta.y]);
                }
                if response.hovered() {
                    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll != 0.0 {
                        self.camera.zoom(scroll);
                    }
                }

                let base = self.sim.view();
                // Gentle play-window follow of the controlled entity (yaw,
                // pitch and distance stay user-controlled; no forced lock).
                if let GameRuntime::Loaded(session) = &self.runtime {
                    let target_id = session.target();
                    if let Some(p) = base.iter().find(|p| p.id == target_id) {
                        self.camera.target = engine_render::follow_camera_target(
                            self.camera.target,
                            p.position,
                            dt,
                        );
                    }
                }
                let mut entities = crate::editor::compose_entities(&self.scenario, &base);
                let player_pos = target_id
                    .and_then(|id| base.iter().find(|p| p.id == id).map(|p| p.position));
                crate::apply_door_visuals_with(
                    &self.sim,
                    &self.scenario,
                    &mut entities,
                    player_pos,
                    &mut self.door_swing,
                );
                let cycle_seconds = engine_render::assets()
                    .get("runner_v2")
                    .and_then(|a| a.animation.as_ref())
                    .map(|a| a.duration_seconds)
                    .unwrap_or(0.833333);
                let run_time = run_phase_from_distance(self.run_distance, cycle_seconds);
                // Stair direction inside a footprint: normal grounded/climb
                // frames, plus short stair-step drops while descending (so
                // walking down the steps reads stairs_down instead of Jump
                // flicker). Explicit jump presses and real falls (outside the
                // footprint or fast descent) still win and play Jump.
                let raw_stair_dir = target_id.and_then(|id| {
                    self.sim.view().into_iter().find(|p| p.id == id).and_then(|p| {
                        crate::stairs::stair_motion_at(
                            &self.stair_footprints,
                            p.position[0],
                            p.position[2],
                            [p.velocity[0], p.velocity[2]],
                        )
                    })
                });
                let stair_dir = stair_dir_decision(
                    raw_stair_dir,
                    self.ground.jumping,
                    grounded,
                    self.ground.air_time,
                    vertical_velocity,
                );
                // Stairs inside the footprint carry their own grounded step
                // continuity (no transient Jump on a stair step drop).
                let grounded_eff = grounded || stair_dir.is_some();
                let target_view = target_id
                    .and_then(|id| self.sim.view().into_iter().find(|p| p.id == id));
                let hspeed_now = target_view
                    .map(|p| engine_render::horizontal_speed(p.velocity))
                    .unwrap_or(0.0);
                let runner_asset = engine_render::assets().get("runner_v2");
                let anim_state = runner_asset.map(|a| {
                    engine_render::select_character_state_stairs(
                        grounded_eff,
                        hspeed_now,
                        self.ground.jumping,
                        !grounded_eff,
                        self.carrying,
                        stair_dir,
                        a.jump.is_some(),
                        a.carry.is_some(),
                        a.carry_run.is_some(),
                        a.stairs_up.is_some(),
                        a.stairs_down.is_some(),
                    )
                });
                // Advance the stair clips' own phase clocks by distance moved
                // this frame (works through unsupported stair-climb push-ups;
                // frozen/test frames have steps == 0 so nothing advances).
                let up_dur = runner_asset
                    .and_then(|a| a.stairs_up.as_ref())
                    .map(|c| c.duration_seconds)
                    .unwrap_or(0.666667);
                let down_dur = runner_asset
                    .and_then(|a| a.stairs_down.as_ref())
                    .map(|c| c.duration_seconds)
                    .unwrap_or(0.666667);
                let stair_distance = hspeed_now * steps as f32 * self.sim.config().fixed_dt;
                step_stair_phases(
                    anim_state,
                    stair_distance,
                    &mut self.stairs_up_time,
                    &mut self.stairs_down_time,
                    up_dur,
                    down_dur,
                );
                let stair_phase = match anim_state {
                    Some(engine_render::CharacterState::StairsUp) => Some(self.stairs_up_time),
                    Some(engine_render::CharacterState::StairsDown) => {
                        Some(self.stairs_down_time)
                    }
                    _ => None,
                };
                let ctx_run_time = stair_phase.unwrap_or(run_time);
                if self.trace {
                    if let Some(p) = target_view {
                        if true {
                            let st = anim_state;
                            let line = format!(
                                "step={} tick={} pos=({:.2},{:.2},{:.2}) vy={:+.2} hspeed={:.2} grounded={} jumping={} carrying={} stairs={:?} state={:?} phase={:.3}",
                                self.auto_step, self.sim.tick(), p.position[0], p.position[1], p.position[2],
                                p.velocity[1], hspeed_now, grounded, self.ground.jumping, self.carrying,
                                stair_dir, st, stair_phase.unwrap_or(run_time)
                            );
                            let key = format!("{:?}|{}|{}|{:?}", st, self.carrying, self.ground.jumping, stair_dir);
                            if self.trace_last.as_deref() != Some(key.as_str())
                                || self.auto_step % 20 == 0
                            {
                                self.trace_last = Some(key);
                                eprintln!("[play] {line}");
                            }
                        }
                    }
                }
                let focus = target_id.map(|id| {
                    (
                        id,
                        crate::CharacterCtx {
                            facing_yaw: Some(self.facing_yaw_deg),
                            grounded: grounded_eff,
                            run_time: Some(ctx_run_time),
                            carrying: self.carrying,
                            jumping: self.ground.jumping,
                            vertical_velocity,
                            jump_speed: target_controls
                                .as_ref()
                                .map(|c| c.jump_impulse)
                                .unwrap_or(4.8),
                            stairs: stair_dir,
                        },
                    )
                });
                let (instances, parts) = crate::build_entity_visuals_with_ctx(
                    engine_render::assets(),
                    &self.scenario,
                    &entities,
                    &std::collections::BTreeSet::new(),
                    self.sim.tick(),
                    self.sim.config().fixed_dt,
                    focus,
                );

                if let Some(render_state) = &self.render_state {
                    let frame = SceneFrame {
                        instances: std::sync::Arc::from(instances),
                        parts: std::sync::Arc::from(parts),
                        mode: ViewMode::View3D,
                        camera: self.camera,
                        half_extent: self.scenario.half_extent,
                    };
                    engine_render::paint_scene(ui.painter(), rect, render_state, frame);
                }

                let goal = match &self.runtime {
                    GameRuntime::Loaded(session) => session.objective().cloned(),
                    _ => None,
                };
                if let Some(obj) = &goal {
                    crate::draw_goal_wireframe(
                        ui.painter(),
                        &self.camera,
                        ViewMode::View3D,
                        aspect,
                        rect,
                        obj.center,
                        obj.radius,
                    );
                }
                crate::draw_axis_gizmo(ui.painter(), rect, &self.camera, ViewMode::View3D);

                // Minimal HUD: status line + controls note.
                let (status, loaded) = game_hud_line(&self.runtime, self.sim.tick(), true, false);
                let status_kind = match &self.runtime {
                    GameRuntime::Loaded(session) => Some(session.status()),
                    _ => None,
                };
                let controls = match &self.runtime {
                    GameRuntime::Loaded(session) => play_controls_note(session.controls()),
                    _ => "R restart · Esc close · F1 controls".to_owned(),
                };
                egui::Area::new(egui::Id::unique("play_hud"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(rect.left_top() + egui::vec2(12.0, 12.0))
                    .show(&ctx, |ui| {
                        egui::Frame::new()
                            .fill(PANEL)
                            .stroke(egui::Stroke::new(1.0, BORDER))
                            .inner_margin(egui::Margin::symmetric(10, 7))
                            .corner_radius(8.0)
                            .show(ui, |ui| {
                                let status_rt = RichText::new(status).size(14.0).strong().monospace();
                                ui.label(match status_kind {
                                    Some(GameStatus::Won) => status_rt.color(YELLOW),
                                    Some(GameStatus::Lost) => style::error_text(status_rt),
                                    _ if loaded => status_rt.color(TEXT),
                                    _ if matches!(self.runtime, GameRuntime::Error(_)) => {
                                        style::error_text(status_rt)
                                    }
                                    _ => status_rt.color(MUTED),
                                });
                                ui.label(
                                    RichText::new(controls)
                                        .size(11.0)
                                        .monospace()
                                        .color(MUTED),
                                );
                            });
                    });
                if self.controls_open {
                    let cfg = match &self.runtime {
                        GameRuntime::Loaded(session) => session.controls().clone(),
                        _ => ControlsConfig::default(),
                    };
                    let rows = control_binding_rows(&cfg);
                    egui::Area::new(egui::Id::unique("controls_menu"))
                        .order(egui::Order::Foreground)
                        .anchor(egui::Align2::CENTER_TOP, [0.0, 72.0])
                        .show(&ctx, |ui| {
                            egui::Frame::new()
                                .fill(PANEL)
                                .stroke(egui::Stroke::new(1.0, BORDER))
                                .inner_margin(egui::Margin::symmetric(14, 10))
                                .corner_radius(10.0)
                                .show(ui, |ui| {
                                    ui.set_min_width(230.0);
                                    ui.label(
                                        RichText::new("CONTROLS")
                                            .size(13.0)
                                            .strong()
                                            .color(PURPLE_SOFT),
                                    );
                                    ui.separator();
                                    egui::Grid::new("controls_menu_grid")
                                        .num_columns(2)
                                        .spacing([18.0, 4.0])
                                        .show(ui, |ui| {
                                            for (label, key) in &rows {
                                                ui.label(
                                                    RichText::new(label)
                                                        .size(11.5)
                                                        .color(MUTED),
                                                );
                                                ui.label(
                                                    RichText::new(key)
                                                        .size(11.5)
                                                        .strong()
                                                        .monospace()
                                                        .color(TEXT),
                                                );
                                                ui.end_row();
                                            }
                                        });
                                });
                        });
                }
            });
        ctx.request_repaint();
    }
}

pub fn run_play_window(scenario: Scenario, save_path: Option<PathBuf>) -> eframe::Result {
    run_play_window_with_auto_inputs(scenario, save_path, false, None)
}

/// Play window with optional controls overlay opened at startup (`--controls`).
pub fn run_play_window_with_controls(
    scenario: Scenario,
    save_path: Option<PathBuf>,
    controls_open: bool,
) -> eframe::Result {
    run_play_window_with_auto_inputs(scenario, save_path, controls_open, None)
}

/// Map one auto-input state to the same `held` egui keys as real keyboard
/// input, using the session's configured bindings (camera-relative mapping
/// then happens in `InputLatch::step_input` exactly like real keys).
pub fn auto_held_keys(
    controls: &ControlsConfig,
    cur: &crate::auto_inputs::AutoInput,
) -> Vec<egui::Key> {
    let mut keys = Vec::new();
    for (on, name) in [
        (cur.left, controls.keys.left.as_str()),
        (cur.right, controls.keys.right.as_str()),
        (cur.forward, controls.keys.forward.as_str()),
        (cur.back, controls.keys.back.as_str()),
        (cur.jump, controls.keys.jump.as_str()),
    ] {
        if on {
            if let Some(k) = egui_key_from_name(name) {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
    }
    if cur.run {
        if let Some(k) = egui_key_from_name(&controls.run_key) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    keys
}

/// Play window with scripted synthetic inputs (`--auto-inputs`): the real
/// window plays live; each fixed step uses the script's key state through the
/// same `InputLatch` + `GameSession` path as real keyboard input.
pub fn run_play_window_with_auto_inputs(
    scenario: Scenario,
    save_path: Option<PathBuf>,
    controls_open: bool,
    auto_inputs: Option<crate::auto_inputs::AutoInputScript>,
) -> eframe::Result {
    run_play_window_with_inputs(scenario, save_path, controls_open, auto_inputs, None)
}

/// Play window with scripted inputs and/or a FIFO command input
/// (`--input-fifo <path>` / env `ENGINE_PLAY_INPUT_FIFO`).
pub fn run_play_window_with_inputs(
    scenario: Scenario,
    save_path: Option<PathBuf>,
    controls_open: bool,
    auto_inputs: Option<crate::auto_inputs::AutoInputScript>,
    input_fifo: Option<PathBuf>,
) -> eframe::Result {
    let native_options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: engine_render::wgpu_configuration(),
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([640.0, 420.0])
            .with_title(PLAY_WINDOW_TITLE),
        ..Default::default()
    };
    eframe::run_native(
        "Graphical_Simulation — game",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(PlayWindowApp::new(
                cc,
                scenario,
                save_path,
                controls_open,
                auto_inputs,
                input_fifo,
            )))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_window_title_and_controls_note() {
        assert_eq!(PLAY_WINDOW_TITLE, "Graphical_Simulation — game");
        assert_eq!(
            play_controls_note(&ControlsConfig::default()),
            "move W/A/S/D · jump Space · Shift run · E grab/place · 5 launch · R restart · Esc close · F1 controls"
        );
        let mut custom = ControlsConfig::default();
        custom.grab_key = "KeyG".into();
        custom.throw_key = "3".into();
        let rows = control_binding_rows(&custom);
        assert!(rows.iter().any(|(l, k)| l == "Grab / place" && k == "G"));
        assert!(rows.iter().any(|(l, k)| l == "Launch" && k == "3"));
        assert!(rows.iter().any(|(l, k)| l == "Controls" && k == "F1"));
        assert!(rows.iter().any(|(l, k)| l == "Close" && k == "Esc"));
        assert!(rows.iter().any(|(l, k)| l == "Restart" && k == "R"));
        assert!(rows.iter().any(|(l, k)| l == "Move forward" && k == "W"));
        // Controls menu keys: F1 toggles; Esc closes overlay before window.
        assert!(!controls_after_f1(true));
        assert!(controls_after_f1(false));
        assert_eq!(controls_after_esc(true), (false, false));
        assert_eq!(controls_after_esc(false), (false, true));
    }

    #[test]
    fn shift_run_maps_through_controls_fifo_and_auto_inputs() {
        use crate::auto_inputs::{AutoInput, AutoInputScript};
        use crate::input_fifo::parse_fifo_key;
        let controls = ControlsConfig::default();
        let walk = InputLatch::new().step_input(&controls, &[egui::Key::W], 0.0);
        let run_l = InputLatch::new().step_input(
            &controls,
            &[egui::Key::W, egui::Key::ShiftLeft],
            0.0,
        );
        let run_r = InputLatch::new().step_input(
            &controls,
            &[egui::Key::W, egui::Key::ShiftRight],
            0.0,
        );
        assert!(walk.forward && !walk.run);
        assert!(run_l.forward && run_l.run, "ShiftLeft sets run");
        assert!(run_r.forward && run_r.run, "ShiftRight sets run");
        // Custom run binding.
        let mut custom = ControlsConfig::default();
        custom.run_key = "KeyR".into();
        let i = InputLatch::new().step_input(&custom, &[egui::Key::W, egui::Key::R], 0.0);
        assert!(i.forward && i.run);
        // Auto-inputs JSONL "run": true maps to the same held shift key.
        let auto = AutoInput { forward: true, run: true, ..Default::default() };
        assert!(auto.any());
        let keys = auto_held_keys(&controls, &auto);
        assert!(keys.contains(&egui::Key::W) && keys.contains(&egui::Key::ShiftLeft), "{keys:?}");
        let ai = InputLatch::new().step_input(&controls, &keys, 0.0);
        assert!(ai.forward && ai.run);
        let script = AutoInputScript::parse("{\"step\":1,\"forward\":true,\"run\":true}\n").unwrap();
        let st = script.input_at(1);
        assert!(st.forward && st.run);
        // FIFO keys.
        assert_eq!(parse_fifo_key("shift"), Some(egui::Key::ShiftLeft));
        assert_eq!(parse_fifo_key("shiftright"), Some(egui::Key::ShiftRight));
        // Shift+hud/controls rows.
        let rows = control_binding_rows(&controls);
        assert!(rows.iter().any(|(l, k)| l == "Run" && k == "Shift"), "{rows:?}");
        assert!(play_controls_note(&controls).contains("Shift run"));
    }

    #[test]
    fn input_latch_grab_throw_edges_once_per_press() {
        let keys = ControlsConfig::default();
        let mut latch = InputLatch::new();
        assert!(!latch.pending_grab() && !latch.pending_throw());
        latch.latch_grab();
        latch.latch_throw();
        let input = latch.step_input(&keys, &[], 0.0);
        assert!(input.grab && input.throw);
        latch.consume_edges();
        let next = latch.step_input(&keys, &[], 0.0);
        assert!(!next.grab && !next.throw);
        // Held keys do not repeat grab/throw: only latched edges pass through.
        let held = latch.step_input(&keys, &[egui::Key::E, egui::Key::Num5], 0.0);
        assert!(!held.grab && !held.throw);
        // Default launch key "5" maps from Num5/Digit5.
        assert_eq!(egui_key_from_name(&keys.grab_key), Some(egui::Key::E));
        assert_eq!(egui_key_from_name(&keys.throw_key), Some(egui::Key::Num5));
    }

    #[test]
    fn input_latch_keeps_quick_jump_tap_until_consumed() {
        let keys = ControlsConfig::default();
        let mut latch = InputLatch::new();
        assert!(!latch.pending_jump());
        latch.latch_jump();
        assert!(latch.pending_jump());
        latch.consume_jump();
        assert!(!latch.pending_jump());
        let mut latch = InputLatch::new();
        assert!(!latch.step_input(&keys, &[], 0.0).jump);
        // Frame with a tap: key-down event arrives, key already released before
        // the fixed step (held list empty). Latch keeps jump for that step.
        latch.latch_jump();
        let step1 = latch.step_input(&keys, &[], 0.0);
        assert!(step1.jump);
        assert!(!step1.forward && !step1.left && !step1.right && !step1.back);
        latch.consume_jump();
        assert!(!latch.pending_jump());
        assert!(!latch.step_input(&keys, &[], 0.0).jump);
        // Multiple taps before a step still latch once and clear after use.
        latch.latch_jump();
        latch.latch_jump();
        assert!(latch.step_input(&keys, &[], 0.0).jump);
        latch.consume_jump();
        assert!(!latch.step_input(&keys, &[], 0.0).jump);
    }

    #[test]
    fn held_wasd_and_jump_map_together_without_dropping_keys() {
        use eframe::egui::Key;
        let keys = ControlsConfig::default();
        let latch = InputLatch::new();
        // All held keys are read together (no first-key-wins) at yaw 0 fallback.
        let w_a_space = latch.step_input(&keys, &[Key::W, Key::A, Key::Space], 0.0);
        assert!(w_a_space.forward && w_a_space.left && w_a_space.jump);
        assert!(!w_a_space.back && !w_a_space.right);
        let w_d_space = latch.step_input(&keys, &[Key::W, Key::D, Key::Space], 0.0);
        assert!(w_d_space.forward && w_d_space.right && w_d_space.jump);
        let s_space = latch.step_input(&keys, &[Key::S, Key::Space], 0.0);
        assert!(s_space.back && s_space.jump);
        // Key-down edge mapping for quick-tap detection.
        assert_eq!(egui_key_from_name(&keys.keys.jump), Some(Key::Space));
        // Latched jump combines with a held direction key.
        let mut latch = InputLatch::new();
        latch.latch_jump();
        let input = latch.step_input(&keys, &[Key::D], 0.0);
        assert!(input.right && input.jump);
        // Custom jump binding is honored for both held and edge detection.
        let mut custom = ControlsConfig::default();
        custom.keys.jump = "KeyE".into();
        assert_eq!(egui_key_from_name(&custom.keys.jump), Some(Key::E));
        let input = InputLatch::new().step_input(&custom, &[Key::W, Key::E], 0.0);
        assert!(input.forward && input.jump);
    }

    #[test]
    fn facing_follows_desired_input_all_directions_and_camera_yaws() {
        use engine_game::GameInput;
        use std::f32::consts::{FRAC_PI_2, PI};
        let combos: [(GameInput, [f32; 2]); 8] = [
            (GameInput::new(false, false, true, false, false), [0.0, 1.0]),
            (GameInput::new(false, true, true, false, false), [1.0, 1.0]),
            (GameInput::new(false, true, false, false, false), [1.0, 0.0]),
            (GameInput::new(false, true, false, true, false), [1.0, -1.0]),
            (GameInput::new(false, false, false, true, false), [0.0, -1.0]),
            (GameInput::new(true, false, false, true, false), [-1.0, -1.0]),
            (GameInput::new(true, false, false, false, false), [-1.0, 0.0]),
            (GameInput::new(true, false, true, false, false), [-1.0, 1.0]),
        ];
        for cam_yaw in [0.0f32, FRAC_PI_2, PI] {
            for (input, _label) in combos {
                let desired = camera_relative_desired_dir(cam_yaw, input).unwrap();
                let mut last = [0.0, 1.0];
                let mut yaw = 0.0f32;
                for _ in 0..120 {
                    let (d, y) = update_facing(last, yaw, input, cam_yaw, 1.0 / 60.0);
                    last = d;
                    yaw = y;
                }
                assert_eq!(last, desired, "last dir matches desired at yaw {cam_yaw}");
                let r = engine_render::rotation_matrix_deg([0.0, yaw, 0.0]);
                let fwd = [r[0][2], r[2][2]];
                let dot = fwd[0] * desired[0] + fwd[1] * desired[1];
                assert!(dot > 0.99, "facing dot {dot} for yaw {cam_yaw} input {input:?}");
                // Stop: keeps last direction and facing (no flip on stop/collision).
                let (d2, y2) =
                    update_facing(last, yaw, engine_game::GameInput::NONE, cam_yaw, 1.0 / 60.0);
                assert_eq!(d2, desired);
                assert!((y2 - yaw).abs() < 1e-4, "stop must keep facing");
                // Traveling opposite to facing (bounce/collision push) cannot
                // change facing: update_facing only sees input, not velocity.
                let (d3, y3) = update_facing(d2, y2, engine_game::GameInput::NONE, cam_yaw, 1.0 / 60.0);
                assert_eq!(d3, desired);
                assert!((y3 - yaw).abs() < 1e-4);
            }
        }
        // 180-degree input change turns smoothly, never snaps on one frame.
        let (_, y1) = update_facing(
            [0.0, 1.0],
            0.0,
            GameInput::new(true, false, false, false, false),
            0.0,
            1.0 / 60.0,
        );
        assert!(
            y1 < 0.0 && y1 > -90.0,
            "smooth turn toward screen-left target -90: {y1}"
        );
        assert!(y1 != 0.0);
    }

    #[test]
    fn camera_relative_wasd_maps_by_yaw_and_normalizes_diagonals() {
        use eframe::egui::Key;
        use std::f32::consts::FRAC_PI_2;
        let keys = ControlsConfig::default();
        let step = |held: &[Key], yaw: f32| {
            camera_relative_game_input_controls(&keys, held.iter().copied(), yaw)
        };
        // yaw 0 fallback: unchanged old world axes (W=+Z, S=-Z, A=-X, D=+X).
        let w = step(&[Key::W], 0.0);
        assert!(w.forward && !w.back && !w.left && !w.right);
        let d = step(&[Key::D], 0.0);
        assert!(d.right && !d.left && !d.forward && !d.back);
        let diag = step(&[Key::W, Key::D], 0.0);
        assert!(diag.forward && diag.right && !diag.back && !diag.left);
        // yaw 90 deg (camera at +Z looking -Z): W = away = -Z (back), D = +X.
        let w90 = step(&[Key::W], FRAC_PI_2);
        assert!(w90.back && !w90.forward && !w90.left && !w90.right);
        let s90 = step(&[Key::S], FRAC_PI_2);
        assert!(s90.forward && !s90.back);
        let d90 = step(&[Key::D], FRAC_PI_2);
        assert!(d90.right && !d90.left);
        let a90 = step(&[Key::A], FRAC_PI_2);
        assert!(a90.left && !a90.right);
        let diag90 = step(&[Key::W, Key::D], FRAC_PI_2);
        assert!(diag90.back && diag90.right && !diag90.forward && !diag90.left);
        // yaw 180 deg (camera at -X looking +X): W = +X (right), D = +Z (forward).
        let w180 = step(&[Key::W], std::f32::consts::PI);
        assert!(w180.right && !w180.left && !w180.forward && !w180.back);
        let d180 = step(&[Key::D], std::f32::consts::PI);
        assert!(d180.forward && !d180.back);
        let diag180 = step(&[Key::W, Key::D], std::f32::consts::PI);
        assert!(diag180.right && diag180.forward);
        // Default-ish 45 deg yaw: W away diagonal = back+left, W+D snaps to back.
        let w45 = step(&[Key::W], 0.785398);
        assert!(w45.back && w45.left && !w45.forward && !w45.right);
        let d45 = step(&[Key::D], 0.785398);
        assert!(d45.right && d45.back);
        // Opposing keys cancel like the old mapping.
        let cancel = step(&[Key::W, Key::S], 0.5);
        assert!(!cancel.forward && !cancel.back && !cancel.left && !cancel.right);
        // Play-window latch path at yaw 90 keeps jump + camera-relative move.
        let mut latch = InputLatch::new();
        latch.latch_jump();
        let input = latch.step_input(&keys, &[Key::W], FRAC_PI_2);
        assert!(input.back && input.jump && !input.forward);
        latch.consume_jump();
        let input = latch.step_input(&keys, &[Key::D, Key::Space], FRAC_PI_2);
        assert!(input.right && input.jump);
    }
    #[test]
    fn ground_state_jump_immediate_stairs_ledge_fall_and_carry() {
        use engine_render::select_character_state_full;
        use engine_render::CharacterState::*;
        let state = |g: &GroundState, grounded: bool, hspeed: f32, carrying: bool| {
            select_character_state_full(
                grounded,
                hspeed,
                g.jumping,
                !grounded && !g.jumping,
                carrying,
                true,
                true,
                true,
            )
        };
        let dt = 1.0 / 60.0;
        // Jump from ground: immediate Jump state before the impulse step lands,
        // then rising stays Jump (support contact during takeoff included).
        let mut g = GroundState::default();
        assert_eq!(g.update(true, 0.0, dt, 1), true);
        g.press_jump();
        assert_eq!(state(&g, true, 2.0, false), Jump, "jump press switches immediately");
        let grounded = g.update(true, 4.7, dt, 1);
        assert_eq!(state(&g, grounded, 2.0, false), Jump, "rising stays Jump");
        // Airborne phases until landing: up, apex, descent all Jump.
        for vy in [3.5, 1.0, 0.0, -1.0, -3.5] {
            let grounded = g.update(false, vy, dt, 1);
            assert_eq!(state(&g, grounded, 2.0, false), Jump, "air vy={vy} plays Jump");
        }
        // Landing clears the jump once a step ran -> Run while holding forward.
        let grounded = g.update(true, 0.0, dt, 1);
        assert!(grounded && !g.jumping);
        assert_eq!(state(&g, grounded, 2.0, false), Run);
        assert_eq!(state(&g, grounded, 0.0, false), Idle);

        // Climbing stairs/ramp: the solver pushes the body up at a slow steady
        // vy (~0.7) with is_supported false for many frames; must stay Run.
        let mut g = GroundState::default();
        for i in 0..34 {
            let grounded = g.update(false, 0.7, dt, 1);
            assert!(grounded && !g.jumping, "climb frame {i} stays grounded");
            assert_eq!(state(&g, grounded, 2.0, false), Run, "climb frame {i} stays Run");
        }
        // Brief unsupported contact gaps while moving on stairs stay Run.
        let mut g = GroundState::default();
        for i in 0..6 {
            let supported = i % 2 == 0;
            let grounded = g.update(supported, 0.3, dt, 1);
            assert_eq!(state(&g, grounded, 2.0, false), Run, "stairs gap {i} keeps Run");
        }
        // Climb then real jump: press_jump while climbing still enters Jump.
        g.press_jump();
        let grounded = g.update(false, 4.5, dt, 1);
        assert_eq!(state(&g, grounded, 2.0, false), Jump);
        let grounded = g.update(true, 0.0, dt, 1);
        assert!(!g.jumping && grounded);

        // Stair descent: ~0.2 s drop per step at slow negative vy stays Run
        // (no Jump flicker), repeated step drops never flash Jump.
        for step in 0..4 {
            let mut g = GroundState::default();
            let mut grounded = true;
            for i in 0..12 {
                let vy = -0.3 * (i as f32 + 1.0) * 0.35;
                grounded = g.update(false, vy, dt, 1);
                assert_eq!(state(&g, grounded, 2.0, false), Run, "step {step} frame {i}");
            }
            assert!(grounded);
        }
        // Unsupported gap longer than the step-drop grace turns airborne.
        let mut g = GroundState::default();
        let mut last = true;
        for _ in 0..20 {
            last = g.update(false, -0.4, dt, 1);
        }
        assert!(!g.grounded && !last);
        assert_eq!(state(&g, last, 2.0, false), Jump);

        // Falling off a height without jumping: fast descent switches to Jump
        // immediately and plays the Jump descent clip (no landing clear).
        let mut g = GroundState::default();
        let grounded = g.update(false, -2.5, dt, 1);
        assert!(!grounded && !g.jumping);
        assert_eq!(state(&g, grounded, 2.0, false), Jump);
        let grounded = g.update(true, 0.0, dt, 1);
        assert!(grounded && !g.jumping);
        assert_eq!(state(&g, grounded, 2.0, false), Run);

        // Carry: moving + carry_run -> CarryRun, still -> Carry, airborne -> Jump.
        let mut g = GroundState::default();
        let grounded = g.update(true, 0.0, dt, 1);
        assert_eq!(state(&g, grounded, 1.6, true), CarryRun);
        assert_eq!(state(&g, grounded, 0.0, true), Carry);
        g.press_jump();
        let grounded = g.update(true, 4.7, dt, 1);
        assert_eq!(state(&g, grounded, 1.6, true), Jump);
    }

    #[test]
    fn auto_inputs_map_to_same_held_keys_and_latches_as_real_keys() {
        use crate::auto_inputs::{AutoInput, AutoInputScript};
        let keys = ControlsConfig::default();
        // Script: walk forward steps 1+, jump at 5..6, grab at 8, move right from 10.
        let script = AutoInputScript::parse(
            "{\"step\":1,\"forward\":true}\n{\"step\":5,\"forward\":true,\"jump\":true}\n{\"step\":6,\"forward\":true}\n{\"step\":8,\"grab\":true}\n{\"step\":10,\"right\":true}\n",
        )
        .unwrap();
        // Auto state -> synthetic held keys via the same bindings.
        let step1 = script.input_at(1);
        let h1 = auto_held_keys(&keys, &step1);
        assert_eq!(h1, vec![egui::Key::W], "forward maps to configured W key");
        let latch = InputLatch::new();
        let inp = latch.step_input(&keys, &h1, 0.0);
        assert!(inp.forward && !inp.jump);
        // Jump step: held Space + rising edge latches jump once (like key_pressed).
        let s5 = script.input_at(5);
        let h5 = auto_held_keys(&keys, &s5);
        assert!(h5.contains(&egui::Key::W) && h5.contains(&egui::Key::Space));
        let mut latch = InputLatch::new();
        let mut latch_edges = |prev: AutoInput, cur: AutoInput| {
            if cur.jump && !prev.jump { latch.latch_jump(); }
            if cur.grab && !prev.grab { latch.latch_grab(); }
            if cur.throw && !prev.throw { latch.latch_throw(); }
            let held = auto_held_keys(&keys, &cur);
            let i = latch.step_input(&keys, &held, 0.0);
            latch.consume_edges();
            i
        };
        let i5 = latch_edges(AutoInput::default(), s5);
        assert!(i5.forward && i5.jump, "jump rising edge reaches GameInput");
        let i6 = latch_edges(s5, script.input_at(6));
        assert!(i6.forward && !i6.jump, "released in same step: tap still delivered once");
        let i7 = latch_edges(script.input_at(6), script.input_at(7));
        assert!(!i7.jump);
        // Grab edge latches once even though grab held only one step.
        let i8 = latch_edges(script.input_at(7), script.input_at(8));
        assert!(i8.grab && !i8.throw);
        let i9 = latch_edges(script.input_at(8), script.input_at(9));
        assert!(!i9.grab, "grab is edge-only");
        let i10 = latch_edges(script.input_at(9), script.input_at(10));
        assert!(i10.right && !i10.forward && !i10.grab);
        // Custom binding is honored: jump on E -> auto jump presses E.
        let mut custom = ControlsConfig::default();
        custom.keys.jump = "KeyE".into();
        let hk = auto_held_keys(&custom, &AutoInput { jump: true, ..Default::default() });
        assert_eq!(hk, vec![egui::Key::E]);
        // Without auto inputs, normal held-key path is untouched (same helper).
        let normal = InputLatch::new().step_input(&keys, &[egui::Key::D], 0.0);
        assert!(normal.right && !normal.jump);
    }

    #[test]
    fn stairs_phases_are_own_clocks_independent_of_run_and_continue_on_reentry() {
        use engine_render::{advance_clip_phase, clip_frame_at, CharacterState::*, assets};
        use std::collections::BTreeSet;
        let lib = assets();
        let v2 = lib.get("runner_v2").expect("runner_v2");
        let up = v2.stairs_up.as_ref().expect("real stairs_up");
        let down = v2.stairs_down.as_ref().expect("real stairs_down");
        let dt = 1.0 / 60.0;
        let step_dist = 1.8 * dt;
        let (mut up_p, mut down_p) = (0.0f32, 0.0f32);
        // Running with any inherited run phase never touches the stair clocks.
        for _ in 0..30 {
            step_stair_phases(Some(Run), step_dist, &mut up_p, &mut down_p, up.duration_seconds, down.duration_seconds);
        }
        assert_eq!((up_p, down_p), (0.0, 0.0), "entering stairs from Run starts at the stairs' own phase");
        // Long StairsUp climb: starts at frame 0, sweeps all 16 frames, wraps
        // repeatedly, and the posed character changes every few ticks.
        let mut frames = Vec::new();
        let mut changed = 0;
        let mut prev = v2.pose_for(StairsUp, up_p, 0.0);
        for _ in 0..180 {
            frames.push(clip_frame_at(up_p, up.fps, up.frames));
            let pose = v2.pose_for(StairsUp, up_p, 0.0);
            if pose != prev {
                changed += 1;
                prev = pose;
            }
            step_stair_phases(Some(StairsUp), step_dist, &mut up_p, &mut down_p, up.duration_seconds, down.duration_seconds);
        }
        assert_eq!(frames[0], 0);
        assert_eq!(frames.iter().copied().collect::<BTreeSet<_>>().len(), 16, "all 16 frames visited");
        assert!(frames.windows(2).filter(|w| w[1] < w[0]).count() >= 2, "wraps >= 2 times: {frames:?}");
        assert!(changed > 130, "pose changes across climb ticks: {changed}/180");
        // StairsDown advances its own clock; the stored StairsUp phase stays put.
        let up_saved = up_p;
        let mut dframes = Vec::new();
        let mut dchanged = 0;
        let mut dprev = v2.pose_for(StairsDown, down_p, 0.0);
        for _ in 0..120 {
            dframes.push(clip_frame_at(down_p, down.fps, down.frames));
            let pose = v2.pose_for(StairsDown, down_p, 0.0);
            if pose != dprev {
                dchanged += 1;
                dprev = pose;
            }
            step_stair_phases(Some(StairsDown), step_dist, &mut up_p, &mut down_p, up.duration_seconds, down.duration_seconds);
        }
        assert_eq!(up_p, up_saved, "StairsDown does not advance StairsUp clock");
        assert_eq!(dframes.iter().copied().collect::<BTreeSet<_>>().len(), 16);
        assert!(dframes.windows(2).filter(|w| w[1] < w[0]).count() >= 1);
        assert!(dchanged > 90, "stairs_down pose changes across descent ticks: {dchanged}/120");
        // Run between stairs visits leaves both clocks untouched; re-entry
        // continues the stored phase (no reset to frame 0).
        let saved = (up_p, down_p);
        for _ in 0..15 {
            step_stair_phases(Some(Run), step_dist, &mut up_p, &mut down_p, up.duration_seconds, down.duration_seconds);
        }
        assert_eq!((up_p, down_p), saved);
        let expected = advance_clip_phase(up_p, step_dist, up.duration_seconds);
        step_stair_phases(Some(StairsUp), step_dist, &mut up_p, &mut down_p, up.duration_seconds, down.duration_seconds);
        assert!((up_p - expected).abs() < 1e-5, "StairsUp re-entry continues its clock");
        // Jump / Idle / carry / none never advance the stair clocks.
        let snap = (up_p, down_p);
        for st in [Some(Jump), Some(Idle), Some(Carry), Some(CarryRun), None] {
            step_stair_phases(st, step_dist, &mut up_p, &mut down_p, up.duration_seconds, down.duration_seconds);
        }
        assert_eq!((up_p, down_p), snap);
    }

    #[test]
    fn fast_stair_descent_keeps_stairs_down_and_never_jumps_on_stairs() {
        use crate::stairs::{footprint_contains, scenario_stair_footprints, stair_motion_at};
        use engine_core::Scenario;
        use engine_game::GameSession;
        use engine_render::{CharacterState::*, StairsDir};
        use std::path::PathBuf;

        // Pure decision rules: Down inside footprint survives long airtime /
        // fast fall; leaving footprint (None) or a jump press drops it.
        assert_eq!(
            stair_dir_decision(Some(StairsDir::Down), false, false, 1.2, -4.0),
            Some(StairsDir::Down)
        );
        assert_eq!(stair_dir_decision(None, false, false, 1.2, -4.0), None);
        assert_eq!(stair_dir_decision(Some(StairsDir::Up), false, false, 1.2, -1.0), None);
        assert_eq!(stair_dir_decision(Some(StairsDir::Down), true, true, 0.0, 4.5), None);

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut sc = Scenario::load(root.join("scenarios/game_demo.toml")).expect("game_demo");
        let sidecar = root.join("scenarios/game_demo.game.toml");
        let fps = scenario_stair_footprints(&sc);
        assert_eq!(fps.len(), 1, "one stairs station");
        let fp = fps[0];
        // Layout-independent route: start just south of the actual staircase
        // at the scenario's current spawn elevation (floor height may change).
        let spawn_y = sc.entities[0].position[1];
        sc.entities[0].position = [fp.center[0], spawn_y, fp.center[1] - 1.4];
        let mut session = GameSession::load(&sidecar, &sc).expect("session");
        let mut sim = sc.build().expect("sim");
        let controls = session.controls().clone();
        let asset = engine_render::assets().get("runner_v2").expect("runner_v2");
        let yaw = 0.65;
        let dt = 1.0 / 60.0;
        let mut ground = GroundState::default();
        let mut latch = InputLatch::new();
        let keys = |a: Option<egui::Key>, b: Option<egui::Key>| -> Vec<egui::Key> {
            [a, b].into_iter().flatten().collect()
        };
        let (mut up_frames, mut down_frames, mut down_jump_frames, mut max_down_airtime) =
            (0u32, 0u32, 0u32, 0.0f32);
        let (mut z_start_down, mut z_end_down) = (f32::NEG_INFINITY, f32::INFINITY);
        for frame in 1..=145u32 {
            // Climb +Z across the staircase footprint, stand, descend -Z.
            let held = match frame {
                1..=60 => keys(Some(egui::Key::S), Some(egui::Key::A)),
                61..=70 => Vec::new(),
                71..=145 => keys(Some(egui::Key::W), Some(egui::Key::D)),
                _ => Vec::new(),
            };
            let input = latch.step_input(&controls, &held, yaw);
            session.advance(&mut sim, input).expect("advance");
            latch.consume_edges();
            let p = sim.view().into_iter().find(|p| p.id == 0).unwrap();
            let supported = sim.is_supported(0);
            let vy = p.velocity[1];
            let grounded = ground.update(supported, vy, dt, 1);
            let candidate = stair_motion_at(&fps, p.position[0], p.position[2], [p.velocity[0], p.velocity[2]]);
            let dir = stair_dir_decision(candidate, ground.jumping, grounded, ground.air_time, vy);
            let grounded_eff = grounded || dir.is_some();
            let h = engine_render::horizontal_speed(p.velocity);
            let state = engine_render::select_character_state_stairs(
                grounded_eff, h, ground.jumping, !grounded_eff, false, dir,
                asset.jump.is_some(), asset.carry.is_some(), asset.carry_run.is_some(),
                asset.stairs_up.is_some(), asset.stairs_down.is_some(),
            );
            if footprint_contains(&fp, p.position[0], p.position[2]) {
                match state {
                    StairsUp => up_frames += 1,
                    StairsDown => {
                        down_frames += 1;
                        z_start_down = z_start_down.max(p.position[2]);
                        z_end_down = z_end_down.min(p.position[2]);
                        max_down_airtime = max_down_airtime.max(ground.air_time);
                    }
                    Jump if frame > 70 => {
                        // Falling off the footprint is fine; on-stairs is not.
                        if candidate == Some(StairsDir::Down) && !ground.jumping {
                            down_jump_frames += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        assert!(up_frames > 20, "climb frames StairsUp: {up_frames}");
        assert!(down_frames > 20, "descent frames StairsDown: {down_frames}");
        assert_eq!(down_jump_frames, 0, "no Jump frames while descending on the stairs");
        assert!(z_start_down > fp.center[1] + 0.2 && z_end_down < fp.center[1] - 0.4,
            "descent covers the stairs: {z_start_down:.2} -> {z_end_down:.2}");
        // The pure decision test above covers air_time > 0.5 s; the route also
        // exercises unsupported stair-step drops (> 0.2 s) with no Jump.
        assert!(max_down_airtime > 0.2, "downhill step drops leave support: {max_down_airtime:.2}s");
    }

}
