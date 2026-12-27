//! Pure input -> `EntityAction` mapping and session helper using
//! `Simulation::apply_entity_action` only.

use engine_core::{EntityAction, MAX_ENTITY_SPEED, Scenario, Simulation};
use serde::{Deserialize, Serialize};

use crate::config::{
    ControlMode, ControlsConfig, GameConfig, GameError, GameInput, MovePlane, ObjectiveConfig,
};

/// Grounded jump grace after losing support (seconds): stairs/step flicker and
/// stepping off the top edge still allow a jump for this window.
pub const STEP_DROP_GRACE: f32 = 0.25;
/// Jump-press input buffer (seconds): a rising-edge press while not grounded
/// fires on the first tick grounded/within grace if it lands in time.
pub const JUMP_BUFFER_TIME: f32 = 0.15;

/// Game objective status evaluated by [`GameSession::advance`] /
/// [`GameSession::apply_input`] (also checkable with [`GameSession::evaluate`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameStatus {
    Running,
    Won,
    Lost,
}

/// Result of [`GameSession::advance`] (one input + one physics step).
#[derive(Clone, Debug, PartialEq)]
pub struct GameStep {
    pub actions: Vec<EntityAction>,
    pub status: GameStatus,
    /// Number of session ticks/steps consumed (includes the step just taken).
    pub ticks: u64,
}

/// Movement impulse vector for `input` on the configured plane (zero when no
/// directional input or opposing directions cancel). Diagonal input is
/// normalized to unit length before scaling by `move_impulse`.
fn movement_delta(controls: &ControlsConfig, input: GameInput) -> [f32; 3] {
    let x = (input.right as i32 - input.left as i32) as f32;
    let f = (input.forward as i32 - input.back as i32) as f32;
    if x == 0.0 && f == 0.0 {
        return [0.0, 0.0, 0.0];
    }
    let norm = (x * x + f * f).sqrt();
    let (nx, nf) = if norm > 1.0 { (x / norm, f / norm) } else { (x, f) };
    let m = controls.move_impulse;
    match controls.move_plane {
        // xz plane: right = +X, forward = +Z, jump = +Y.
        MovePlane::Xz => [nx * m, 0.0, nf * m],
        // xy plane: right = +X, forward = +Y, jump = +Y.
        MovePlane::Xy => [nx * m, nf * m, 0.0],
        MovePlane::Unknown(_) => [0.0, 0.0, 0.0],
    }
}

/// Pure deterministic impulse-control mapping (used by
/// `control_mode = "impulse"`): a movement `Impulse` when a direction is
/// pressed (diagonals normalized) followed by an upward `+Y` jump `Impulse`
/// whenever `input.jump` is true. Stateless: holding repeats double-thrust;
/// the default continuous session mode uses [`map_continuous_input`] instead.
pub fn map_game_input(
    controls: &ControlsConfig,
    target: u32,
    input: GameInput,
) -> Vec<EntityAction> {
    let mut actions = Vec::with_capacity(2);
    let delta = movement_delta(controls, input);
    if delta != [0.0, 0.0, 0.0] {
        actions.push(EntityAction::Impulse {
            entity: target,
            delta,
        });
    }
    if input.jump {
        actions.push(EntityAction::Impulse {
            entity: target,
            delta: [0.0, controls.jump_impulse, 0.0],
        });
    }
    actions
}

/// Pure deterministic continuous-control mapping with a surface/zone push:
/// the desired move-plane velocity is the normalized directional input at
/// `move_impulse` (`move_impulse * run_speed_multiplier` while `input.run` is
/// held) composed additively with `surface_velocity` (e.g. conveyor belt or
/// current). Idle -> surface velocity alone (carried); moving with the push ->
/// input + push (faster); moving against it -> input - push (slowed, and with
/// run still advancing slowly unless the push is stronger). Perpendicular
/// velocity is preserved and total speed is capped safely below
/// `engine_core::MAX_ENTITY_SPEED`. Emits one `SetVelocity` when there is
/// directional input or non-zero plane surface velocity (none -> empty so
/// physics damping/friction slows the target), plus a stateless upward jump
/// `Impulse` when `input.jump` is true and fits the speed cap; sessions
/// edge-trigger jump separately. Zero `surface_velocity` matches
/// [`map_continuous_input`] exactly.
pub fn map_continuous_input_with_surface(
    controls: &ControlsConfig,
    target: u32,
    current_velocity: [f32; 3],
    surface_velocity: [f32; 3],
    input: GameInput,
) -> Vec<EntityAction> {
    let x = (input.right as i32 - input.left as i32) as f32;
    let f = (input.forward as i32 - input.back as i32) as f32;
    let has_dir = x != 0.0 || f != 0.0;
    let mut actions = Vec::with_capacity(2);
    let max_safe = MAX_ENTITY_SPEED * 0.9;
    let j = if input.jump { controls.jump_impulse } else { 0.0 };
    // Unit (or axis-aligned) move-plane direction; zero when no direction.
    let (nx, nf) = if has_dir {
        let norm = (x * x + f * f).sqrt();
        if norm > 1.0 { (x / norm, f / norm) } else { (x, f) }
    } else {
        (0.0, 0.0)
    };
    let base_speed = if input.run {
        controls.move_impulse * controls.run_speed_multiplier
    } else {
        controls.move_impulse
    };
    let speed = base_speed.min(max_safe);
    let post_velocity: [f32; 3];
    match controls.move_plane {
        MovePlane::Xz => {
            // Input velocity + surface push on the X/Z plane (additive).
            let mut px = if has_dir { nx * speed } else { 0.0 } + surface_velocity[0];
            let mut pz = if has_dir { nf * speed } else { 0.0 } + surface_velocity[2];
            let has_surface = px.abs() > 1.0e-6 || pz.abs() > 1.0e-6;
            // Preserve the vertical (+Y) velocity. When a jump impulse is
            // requested in the same call, reserve vertical budget for it
            // (shrinking plane speed if needed) so the jump always fires
            // instead of being rejected by the speed cap.
            let mut vy = current_velocity[1];
            if input.jump {
                let after = vy + j;
                if after.abs() > max_safe {
                    vy = if after > 0.0 { max_safe - j } else { -max_safe - j };
                }
            }
            let vertical_after = vy + j;
            let budget_after = (max_safe * max_safe - vertical_after * vertical_after)
                .max(0.0)
                .sqrt();
            let budget_pre = (MAX_ENTITY_SPEED * MAX_ENTITY_SPEED * 0.98 - vy * vy)
                .max(0.0)
                .sqrt();
            let budget = budget_after.min(budget_pre);
            let plane_speed = (px * px + pz * pz).sqrt();
            if plane_speed > budget && plane_speed > 0.0 {
                let k = budget / plane_speed;
                px *= k;
                pz *= k;
            }
            if has_dir || has_surface {
                actions.push(EntityAction::SetVelocity {
                    entity: target,
                    velocity: [px, vy, pz],
                });
            }
            post_velocity = [px, vy + j, pz];
        }
        MovePlane::Xy => {
            // Input velocity + surface push on the X/Y plane (additive).
            let mut vx = if has_dir { nx * speed } else { 0.0 } + surface_velocity[0];
            let mut vy = if has_dir { nf * speed } else { 0.0 } + surface_velocity[1];
            let has_surface = vx.abs() > 1.0e-6 || vy.abs() > 1.0e-6;
            let vz = current_velocity[2];
            let budget = (max_safe * max_safe - vz * vz).max(0.0).sqrt();
            let plane_speed = (vx * vx + vy * vy).sqrt();
            if plane_speed > budget && plane_speed > 0.0 {
                let k = budget / plane_speed;
                vx *= k;
                vy *= k;
            }
            if input.jump {
                // Solve scale t on the plane vector so (t*plane + jump*Y)
                // stays within max_safe (jump is never dropped for speed).
                let post_sq = vx * vx + (vy + j) * (vy + j) + vz * vz;
                if post_sq > max_safe * max_safe {
                    let a = vx * vx + vy * vy;
                    if a > 1.0e-12 {
                        let b = 2.0 * vy * j;
                        let c = j * j + vz * vz - max_safe * max_safe;
                        let disc = (b * b - 4.0 * a * c).max(0.0).sqrt();
                        let t = ((-b + disc) / (2.0 * a)).clamp(0.0, 1.0);
                        vx *= t;
                        vy *= t;
                    }
                }
            }
            if has_dir || has_surface {
                actions.push(EntityAction::SetVelocity {
                    entity: target,
                    velocity: [vx, vy, vz],
                });
            }
            post_velocity = [vx, vy + j, vz];
        }
        MovePlane::Unknown(_) => {
            if has_dir {
                actions.push(EntityAction::SetVelocity {
                    entity: target,
                    velocity: [0.0, 0.0, 0.0],
                });
            }
            post_velocity = [current_velocity[0], current_velocity[1] + j, current_velocity[2]];
        }
    }
    if input.jump {
        let speed = (post_velocity[0] * post_velocity[0]
            + post_velocity[1] * post_velocity[1]
            + post_velocity[2] * post_velocity[2])
            .sqrt();
        if speed <= MAX_ENTITY_SPEED {
            actions.push(EntityAction::Impulse {
                entity: target,
                delta: [0.0, controls.jump_impulse, 0.0],
            });
        }
    }
    actions
}

/// Pure deterministic continuous-control mapping (no surface push): equivalent
/// to [`map_continuous_input_with_surface`] with zero surface velocity.
/// While a direction is held, emits one `SetVelocity` action placing the
/// target at `move_impulse` speed (`move_impulse * run_speed_multiplier` when
/// `input.run` is held) along the normalized move-plane direction (diagonals
/// normalized), preserving the perpendicular velocity component and capping
/// total speed safely below `engine_core::MAX_ENTITY_SPEED`. No direction
/// input -> empty (physics damping/friction slows the target). If
/// `input.jump` is true a stateless upward impulse is appended when it stays
/// within the speed cap; sessions edge-trigger jump separately.
pub fn map_continuous_input(
    controls: &ControlsConfig,
    target: u32,
    current_velocity: [f32; 3],
    input: GameInput,
) -> Vec<EntityAction> {
    map_continuous_input_with_surface(controls, target, current_velocity, [0.0; 3], input)
}

/// Per-session input state: resolves the controlled entity once from the
/// scenario. In `control_mode = "continuous"` (default), held directions apply
/// a `SetVelocity` each step toward the normalized plane direction at
/// `move_impulse` speed (capped safely below `MAX_ENTITY_SPEED`, perpendicular
/// axis preserved); release emits no movement action (physics damping/friction
/// slows the target). In `control_mode = "impulse"`, impulses fire on
/// input-change edges. Jump is always a rising-edge upward impulse. All actions
/// are applied through `Simulation::apply_entity_action` only.
#[derive(Clone, Debug)]
pub struct GameSession {
    controls: ControlsConfig,
    target: u32,
    prev_input: GameInput,
    objective: Option<ObjectiveConfig>,
    ticks: u64,
    status: GameStatus,
    /// Entity currently carried (also stored in Simulation carry state).
    carried: Option<u32>,
    /// Normalized horizontal facing used for carry/throw anchor (default +Z).
    facing: [f32; 2],
    /// Seconds since last known support (INFINITY until first support).
    since_supported: f32,
    /// Remaining buffered jump-press time (seconds).
    jump_buffer: f32,
    /// True after a jump fired until landing (prevents grace double-jumps).
    jumped: bool,
    /// Entities never eligible for grabbing (player target + player-kind entities).
    excluded_grabs: Vec<u32>,
}

impl GameSession {
    /// Validate `config` against `scenario` and resolve the controlled entity.
    pub fn new(config: GameConfig, scenario: &Scenario) -> Result<Self, GameError> {
        config.validate(scenario)?;
        let target = config.resolve_target(scenario)?;
        let mut excluded_grabs = vec![target];
        for (i, ent) in scenario.entities.iter().enumerate() {
            let id = i as u32;
            if ent.kind == "player" && !excluded_grabs.contains(&id) {
                excluded_grabs.push(id);
            }
        }
        Ok(Self {
            controls: config.controls,
            target,
            prev_input: GameInput::NONE,
            objective: config.objective,
            ticks: 0,
            status: GameStatus::Running,
            carried: None,
            facing: [0.0, 1.0],
            since_supported: f32::INFINITY,
            jump_buffer: 0.0,
            jumped: false,
            excluded_grabs,
        })
    }

    /// Load a sidecar config file and create a session.
    pub fn load(
        path: impl AsRef<std::path::Path>,
        scenario: &Scenario,
    ) -> Result<Self, GameError> {
        Self::new(GameConfig::load(path)?, scenario)
    }

    pub fn controls(&self) -> &ControlsConfig {
        &self.controls
    }

    pub fn target(&self) -> u32 {
        self.target
    }

    pub fn objective(&self) -> Option<&ObjectiveConfig> {
        self.objective.as_ref()
    }

    pub fn status(&self) -> GameStatus {
        self.status
    }

    /// Ticks/steps consumed since creation or [`GameSession::reset`].
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Forget held-key state (e.g. after reset/focus loss) so pressing any
    /// direction or jump is treated as a fresh edge again; also resets objective
    /// status/ticks to Running/0.
    pub fn reset(&mut self) {
        self.prev_input = GameInput::NONE;
        self.ticks = 0;
        self.status = GameStatus::Running;
        self.carried = None;
        self.facing = [0.0, 1.0];
        self.since_supported = f32::INFINITY;
        self.jump_buffer = 0.0;
        self.jumped = false;
    }

    /// Resolve grounded grace + jump buffering for this tick. Returns whether a
    /// jump impulse should fire now; updates timers and the `jumped` latch.
    fn resolve_jump(&mut self, simulation: &Simulation, input: GameInput, supported: bool) -> bool {
        let dt = simulation.config().fixed_dt.max(1.0e-4);
        let vy = Self::target_velocity(simulation, self.target)[1];
        let landed = supported && !(self.jumped && vy > 0.05);
        if landed {
            self.since_supported = 0.0;
            self.jumped = false;
        } else {
            self.since_supported += dt;
        }
        let jump_pressed = input.jump && !self.prev_input.jump;
        if jump_pressed {
            self.jump_buffer = JUMP_BUFFER_TIME;
        }
        let grounded_ok = landed || (!self.jumped && self.since_supported <= STEP_DROP_GRACE);
        if grounded_ok && self.jump_buffer > 0.0 {
            self.jump_buffer = 0.0;
            self.jumped = true;
            true
        } else {
            if self.jump_buffer > 0.0 {
                self.jump_buffer = (self.jump_buffer - dt).max(0.0);
            }
            false
        }
    }

    /// Currently carried entity id, if any (HUD/state for the app).
    pub fn carried_entity(&self) -> Option<u32> {
        self.carried
    }

    pub fn is_carrying(&self) -> bool {
        self.carried.is_some()
    }

    /// Current horizontal facing `[x, z]` (unit length; default +Z).
    pub fn facing(&self) -> [f32; 2] {
        self.facing
    }

    /// Override horizontal facing (e.g. from app camera yaw); zero/non-finite ignored.
    pub fn set_facing(&mut self, facing: [f32; 2]) {
        let len = (facing[0] * facing[0] + facing[1] * facing[1]).sqrt();
        if len.is_finite() && len > 1.0e-6 {
            self.facing = [facing[0] / len, facing[1] / len];
        }
    }

    fn update_facing(&mut self, input: GameInput) {
        let x = (input.right as i32 - input.left as i32) as f32;
        let z = (input.forward as i32 - input.back as i32) as f32;
        if x != 0.0 || z != 0.0 {
            self.set_facing([x, z]);
        }
    }

    fn carry_anchor(&self) -> [f32; 3] {
        [
            self.facing[0] * self.controls.carry_offset,
            self.controls.carry_height,
            self.facing[1] * self.controls.carry_offset,
        ]
    }

    fn handle_carry(
        &mut self,
        simulation: &mut Simulation,
        grab_edge: bool,
        throw_edge: bool,
    ) -> Result<(), GameError> {
        let anchor = self.carry_anchor();
        if let Some(_entity) = self.carried {
            if throw_edge {
                let pv = Self::target_velocity(simulation, self.target);
                let mut v = [
                    pv[0] + self.facing[0] * self.controls.throw_speed,
                    pv[1] + self.controls.throw_up,
                    pv[2] + self.facing[1] * self.controls.throw_speed,
                ];
                let cap = MAX_ENTITY_SPEED * 0.95;
                let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                if speed > cap {
                    let k = cap / speed;
                    v = [v[0] * k, v[1] * k, v[2] * k];
                }
                simulation
                    .release_carried(v)
                    .map_err(|e| GameError::new("carried", format!("throw failed: {e}")))?;
                self.carried = None;
            } else if grab_edge {
                simulation
                    .release_carried([0.0, 0.0, 0.0])
                    .map_err(|e| GameError::new("carried", format!("place failed: {e}")))?;
                self.carried = None;
            } else {
                simulation
                    .set_carry_offset(anchor)
                    .map_err(|e| GameError::new("carried", format!("carry update failed: {e}")))?;
            }
        } else if grab_edge {
            if let Some(entity) = simulation.nearest_grabbable_excluding(
                self.target,
                self.controls.carry_reach,
                self.controls.max_carry_size,
                &self.excluded_grabs,
            ) {
                simulation
                    .attach_carried(self.target, entity, anchor)
                    .map_err(|e| GameError::new("carried", format!("grab failed: {e}")))?;
                self.carried = Some(entity);
            } else if let Some(door) = Self::nearest_interact_door(
                simulation,
                self.target,
                self.controls.interact_reach,
            ) {
                simulation.toggle_interact_door(door);
            }
        }
        Ok(())
    }

    /// Nearest interactive door within `reach` of the player target position
    /// (ties broken by lowest entity id). Grabbable-body pickup takes priority.
    fn nearest_interact_door(simulation: &Simulation, target: u32, reach: f32) -> Option<u32> {
        let view = simulation.view();
        let from = view.iter().find(|p| p.id == target)?.position;
        let r2 = reach * reach;
        let mut best: Option<(f32, u32)> = None;
        for id in simulation.interact_door_ids() {
            let Some(p) = view.iter().find(|p| p.id == id) else { continue };
            let dx = p.position[0] - from[0];
            let dy = p.position[1] - from[1];
            let dz = p.position[2] - from[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= r2 && best.map_or(true, |(bd, bid)| d2 < bd || (d2 == bd && id < bid)) {
                best = Some((d2, id));
            }
        }
        best.map(|(_, id)| id)
    }

    fn player_in_zone(&self, simulation: &Simulation, objective: &ObjectiveConfig) -> bool {
        match simulation.view().into_iter().find(|p| p.id == self.target) {
            Some(p) => {
                let dx = p.position[0] - objective.center[0];
                let dy = p.position[1] - objective.center[1];
                let dz = p.position[2] - objective.center[2];
                dx * dx + dy * dy + dz * dz <= objective.radius * objective.radius
            }
            None => false,
        }
    }

    fn evaluate_status(&mut self, simulation: &Simulation) {
        if self.status != GameStatus::Running {
            return;
        }
        if let Some(objective) = &self.objective {
            if self.player_in_zone(simulation, objective) {
                self.status = GameStatus::Won;
            } else if objective.has_max_steps() && self.ticks >= objective.max_steps {
                self.status = GameStatus::Lost;
            }
        }
    }

    /// Re-evaluate the objective against the current simulation state without
    /// advancing (useful if the app steps the simulation itself).
    pub fn evaluate(&mut self, simulation: &Simulation) -> GameStatus {
        self.evaluate_status(simulation);
        self.status
    }

    fn target_velocity(simulation: &Simulation, target: u32) -> [f32; 3] {
        simulation
            .view()
            .into_iter()
            .find(|p| p.id == target)
            .map(|p| p.velocity)
            .unwrap_or([0.0; 3])
    }

    fn build_actions(
        &mut self,
        input: GameInput,
        current_velocity: [f32; 3],
        surface_velocity: [f32; 3],
        jump_fire: bool,
    ) -> Vec<EntityAction> {
        let actions = match self.controls.control_mode {
            ControlMode::Impulse => {
                // Legacy edge-triggered impulses: movement on direction change,
                // jump on release -> press.
                let mut out = Vec::with_capacity(2);
                let dir_x = input.right as i32 - input.left as i32;
                let dir_f = input.forward as i32 - input.back as i32;
                let prev_x = self.prev_input.right as i32 - self.prev_input.left as i32;
                let prev_f = self.prev_input.forward as i32 - self.prev_input.back as i32;
                if (dir_x != 0 || dir_f != 0) && (dir_x != prev_x || dir_f != prev_f) {
                    let delta = movement_delta(&self.controls, input);
                    if delta != [0.0, 0.0, 0.0] {
                        out.push(EntityAction::Impulse {
                            entity: self.target,
                            delta,
                        });
                    }
                }
                if jump_fire {
                    out.push(EntityAction::Impulse {
                        entity: self.target,
                        delta: [0.0, self.controls.jump_impulse, 0.0],
                    });
                }
                out
            }
            ControlMode::Continuous => {
                // Held directions continuously set plane velocity safely below
                // MAX_ENTITY_SPEED (perpendicular axis preserved), composed
                // additively with any surface/zone push (conveyor/current):
                // idle is carried at surface speed; walk/run with the push is
                // faster, against it slowed. Release with no surface actively
                // brakes the move-plane velocity to zero so the player stops
                // within ~1 step (also clears landing residual). Jump is
                // rising-edge/buffered and grounded-or-grace gated (mid-air
                // presses far from support are ignored); shares speed budget.
                let has_dir = input.left || input.right || input.forward || input.back;
                let step_input = GameInput {
                    jump: jump_fire,
                    ..input
                };
                let mut out = map_continuous_input_with_surface(
                    &self.controls,
                    self.target,
                    current_velocity,
                    surface_velocity,
                    step_input,
                );
                let has_surface = match self.controls.move_plane {
                    MovePlane::Xz => {
                        surface_velocity[0].abs() > 1.0e-6 || surface_velocity[2].abs() > 1.0e-6
                    }
                    MovePlane::Xy => {
                        surface_velocity[0].abs() > 1.0e-6 || surface_velocity[1].abs() > 1.0e-6
                    }
                    MovePlane::Unknown(_) => false,
                };
                if !has_dir && !has_surface {
                    let brake = match self.controls.move_plane {
                        MovePlane::Xz => {
                            let h = (current_velocity[0] * current_velocity[0]
                                + current_velocity[2] * current_velocity[2])
                                .sqrt();
                            (h > 1.0e-5).then_some([0.0, current_velocity[1], 0.0])
                        }
                        MovePlane::Xy => {
                            let h = (current_velocity[0] * current_velocity[0]
                                + current_velocity[1] * current_velocity[1])
                                .sqrt();
                            (h > 1.0e-5).then_some([0.0, 0.0, current_velocity[2]])
                        }
                        MovePlane::Unknown(_) => None,
                    };
                    if let Some(velocity) = brake {
                        out.insert(
                            0,
                            EntityAction::SetVelocity {
                                entity: self.target,
                                velocity,
                            },
                        );
                    }
                }
                out
            }
        };
        self.prev_input = input;
        actions
    }

    /// Build the actions for this step and update input/edge state. Without a
    /// simulation, continuous movement assumes zero perpendicular velocity; use
    /// [`GameSession::apply_input`] / [`GameSession::advance`] for exact
    /// velocity-aware control.
    pub fn actions_for(&mut self, input: GameInput) -> Vec<EntityAction> {
        let jump_fire = input.jump && !self.prev_input.jump;
        self.build_actions(input, [0.0; 3], [0.0; 3], jump_fire)
    }

    fn apply_actions(
        &mut self,
        simulation: &mut Simulation,
        actions: &[EntityAction],
    ) -> Result<(), GameError> {
        for action in actions {
            simulation.apply_entity_action(*action).map_err(|err| {
                GameError::new(
                    format!("entity {}", self.target),
                    format!("control action failed: {err}"),
                )
            })?;
        }
        Ok(())
    }

    /// Apply the input to `simulation` through `apply_entity_action` only and
    /// return the actions applied; increments `ticks` and evaluates the
    /// objective against the current state (no physics step is taken here — use
    /// [`GameSession::advance`] to apply input + step + evaluate in one call).
    /// No input (all false) yields no actions and leaves the simulation
    /// unchanged. Once the game is Won/Lost this is a no-op returning empty.
    pub fn apply_input(
        &mut self,
        simulation: &mut Simulation,
        input: GameInput,
    ) -> Result<Vec<EntityAction>, GameError> {
        if self.status != GameStatus::Running {
            return Ok(Vec::new());
        }
        let velocity = Self::target_velocity(simulation, self.target);
        let surface = simulation.surface_velocity_at(self.target);
        let supported = simulation.is_supported(self.target);
        let jump_fire = self.resolve_jump(simulation, input, supported);
        let grab_edge = input.grab && !self.prev_input.grab;
        let throw_edge = input.throw && !self.prev_input.throw;
        self.update_facing(input);
        let actions = self.build_actions(input, velocity, surface, jump_fire);
        self.apply_actions(simulation, &actions)?;
        self.handle_carry(simulation, grab_edge, throw_edge)?;
        self.ticks += 1;
        self.evaluate_status(simulation);
        Ok(actions)
    }

    /// One game step: apply edge-triggered input actions via
    /// `apply_entity_action`, call `Simulation::step`, increment `ticks`, then
    /// evaluate the objective (inside zone -> Won; explicit `max_steps` and
    /// `ticks >= max_steps` without winning -> Lost; omitted max_steps means no
    /// time limit so it stays Running). After Won/Lost, further `advance` calls
    /// do not step and return empty actions.
    pub fn advance(
        &mut self,
        simulation: &mut Simulation,
        input: GameInput,
    ) -> Result<GameStep, GameError> {
        if self.status != GameStatus::Running {
            return Ok(GameStep {
                actions: Vec::new(),
                status: self.status,
                ticks: self.ticks,
            });
        }
        let velocity = Self::target_velocity(simulation, self.target);
        let surface = simulation.surface_velocity_at(self.target);
        let supported = simulation.is_supported(self.target);
        let jump_fire = self.resolve_jump(simulation, input, supported);
        let grab_edge = input.grab && !self.prev_input.grab;
        let throw_edge = input.throw && !self.prev_input.throw;
        self.update_facing(input);
        let actions = self.build_actions(input, velocity, surface, jump_fire);
        self.apply_actions(simulation, &actions)?;
        self.handle_carry(simulation, grab_edge, throw_edge)?;
        simulation.step();
        self.ticks += 1;
        self.evaluate_status(simulation);
        Ok(GameStep {
            actions,
            status: self.status,
            ticks: self.ticks,
        })
    }
}
