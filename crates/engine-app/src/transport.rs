//! Simulation transport state (Run / Pause / Stop / Step).
//!
//! `Stop` resets the simulation to the scenario's initial state; `Pause`
//! freezes the current state. Both are reachable whenever the sim is not
//! running. `Reset` rebuilds the sim without changing transport state.

use engine_core::{Scenario, ScenarioError, Simulation, SimulationState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportButton {
    Run,
    Pause,
    Stop,
    Step,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportState {
    Stopped,
    Paused,
    Running,
}

#[derive(Clone, Debug)]
pub struct Transport {
    state: TransportState,
    pub accumulator: f32,
}

impl Transport {
    pub fn new(start_paused: bool) -> Self {
        Self {
            state: if start_paused {
                TransportState::Stopped
            } else {
                TransportState::Running
            },
            accumulator: 0.0,
        }
    }

    pub fn state(&self) -> TransportState {
        self.state
    }

    pub fn is_running(&self) -> bool {
        self.state == TransportState::Running
    }

    pub fn is_paused(&self) -> bool {
        !self.is_running()
    }

    pub fn run(&mut self) {
        self.state = TransportState::Running;
        self.accumulator = 0.0;
    }

    /// Stop advancing, keeping the current simulation state.
    pub fn pause(&mut self) {
        self.state = TransportState::Paused;
        self.accumulator = 0.0;
    }

    /// Stop advancing and reset to the scenario's initial state.
    pub fn stop_and_reset(
        &mut self,
        sim: &mut Simulation,
        scenario: &Scenario,
    ) -> Result<(), ScenarioError> {
        let fresh = scenario.build()?;
        *sim = fresh;
        self.state = TransportState::Stopped;
        self.accumulator = 0.0;
        Ok(())
    }

    /// Toggle Run <-> Pause (used by the Space shortcut).
    pub fn toggle_run(&mut self) {
        if self.is_running() {
            self.pause();
        } else {
            self.run();
        }
    }

    pub fn can_step(&self) -> bool {
        !self.is_running()
    }

    /// Top-bar transport buttons: paused/stopped show Run + Stop + Step (+ Reset),
    /// running shows Pause + Stop (+ Reset). Step is only offered while paused.
    pub fn top_bar_buttons(&self) -> Vec<TransportButton> {
        let mut buttons = Vec::new();
        if self.is_running() {
            buttons.push(TransportButton::Pause);
            buttons.push(TransportButton::Stop);
        } else {
            buttons.push(TransportButton::Run);
            buttons.push(TransportButton::Stop);
            buttons.push(TransportButton::Step);
        }
        buttons.push(TransportButton::Reset);
        buttons
    }

    /// Advance exactly one fixed step when not running. Returns false if running.
    pub fn step(&mut self, sim: &mut Simulation) -> bool {
        if self.is_running() {
            return false;
        }
        sim.step();
        if self.state == TransportState::Stopped {
            self.state = TransportState::Paused;
        }
        self.accumulator = 0.0;
        true
    }

    pub fn clear_accumulator(&mut self) {
        self.accumulator = 0.0;
    }

    /// Fixed-timestep loop for one rendered frame; returns executed steps.
    pub fn advance(&mut self, sim: &mut Simulation, dt: f32, speed: f32) -> u32 {
        if !self.is_running() {
            return 0;
        }
        let fixed = sim.config().fixed_dt;
        let max_steps = 16u32;
        self.accumulator += dt * speed;
        let mut steps = 0u32;
        while self.accumulator >= fixed && steps < max_steps {
            sim.step();
            self.accumulator -= fixed;
            steps += 1;
        }
        if self.accumulator > fixed * max_steps as f32 {
            self.accumulator = fixed * max_steps as f32;
        }
        steps
    }
}

/// Rebuild the simulation from the scenario without touching transport state.
pub fn reset_sim(scenario: &Scenario, sim: &mut Simulation) -> Result<(), ScenarioError> {
    *sim = scenario.build()?;
    Ok(())
}

pub const STEP_HISTORY_LIMIT: usize = 128;

/// Bounded stack of captured simulation states (one per step taken), so
/// stepping back restores the exact previous state without replay.
#[derive(Clone, Default)]
pub struct StepHistory {
    states: std::collections::VecDeque<SimulationState>,
}

impl std::fmt::Debug for StepHistory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepHistory")
            .field("len", &self.states.len())
            .finish()
    }
}

impl StepHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_state(&mut self, state: SimulationState) {
        if self.states.len() == STEP_HISTORY_LIMIT {
            self.states.pop_front();
        }
        self.states.push_back(state);
    }

    pub fn pop_state(&mut self) -> Option<SimulationState> {
        self.states.pop_back()
    }

    pub fn clear(&mut self) {
        self.states.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.states.len()
    }

    #[allow(dead_code)]
    pub fn oldest_tick(&self) -> Option<u64> {
        self.states.front().map(|s| s.tick())
    }

    #[allow(dead_code)]
    pub fn newest_tick(&self) -> Option<u64> {
        self.states.back().map(|s| s.tick())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepArrow {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowStepAction {
    None,
    Forward,
    Back,
}

/// Arrow keys steer stepping only while the pointer is over the viewport AND
/// the transport is in the Paused state (not Running, not Stopped).
pub fn arrow_step_action(
    state: TransportState,
    pointer_in_viewport: bool,
    arrow: StepArrow,
) -> ArrowStepAction {
    if !pointer_in_viewport || state != TransportState::Paused {
        return ArrowStepAction::None;
    }
    match arrow {
        StepArrow::Right | StepArrow::Up => ArrowStepAction::Forward,
        StepArrow::Left | StepArrow::Down => ArrowStepAction::Back,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::{Distribution, Region, SpawnRule};

    fn scenario() -> Scenario {
        let mut s = Scenario::default();
        s.seed = 42;
        s.spawn_rules.push(SpawnRule {
            kind: "particle".into(),
            count: 8,
            region: Region::Box {
                min: [-0.5, -0.5, -0.5],
                max: [0.5, 0.5, 0.5],
            },
            distribution: Distribution::Uniform,
            overrides: Default::default(),
        });
        s
    }

    fn fresh() -> (Scenario, Simulation, Transport) {
        let sc = scenario();
        let sim = sc.build().unwrap();
        let transport = Transport::new(true);
        (sc, sim, transport)
    }

    #[test]
    fn initial_state_is_stopped_and_run_starts_advancing() {
        let (_, mut sim, mut t) = fresh();
        assert_eq!(t.state(), TransportState::Stopped);
        assert!(!t.is_running());
        let initial = sim.state_hash();
        t.run();
        assert!(t.is_running());
        let steps = t.advance(&mut sim, 0.1, 1.0);
        assert!(steps > 0);
        assert!(sim.tick() > 0);
        assert_ne!(sim.state_hash(), initial);
    }

    #[test]
    fn pause_freezes_and_run_after_pause_resumes() {
        let (_, mut sim, mut t) = fresh();
        t.run();
        t.advance(&mut sim, 0.1, 1.0);
        t.pause();
        assert_eq!(t.state(), TransportState::Paused);
        assert!(!t.is_running());
        let tick = sim.tick();
        let hash = sim.state_hash();
        assert_eq!(t.advance(&mut sim, 1.0, 4.0), 0);
        assert_eq!(sim.tick(), tick);
        assert_eq!(sim.state_hash(), hash);
        // Run after Pause continues from the paused state (no reset).
        t.run();
        assert!(t.advance(&mut sim, 0.05, 1.0) > 0 || sim.tick() >= tick);
        assert!(sim.tick() >= tick);
        assert_ne!(sim.state_hash(), hash);
    }

    #[test]
    fn stop_from_running_resets_to_initial_state() {
        let (sc, mut sim, mut t) = fresh();
        let initial = sim.state_hash();
        t.run();
        t.advance(&mut sim, 0.1, 1.0);
        assert!(sim.tick() > 0);
        t.stop_and_reset(&mut sim, &sc).unwrap();
        assert_eq!(t.state(), TransportState::Stopped);
        assert!(!t.is_running());
        assert_eq!(sim.tick(), 0);
        assert_eq!(sim.time(), 0.0);
        assert_eq!(sim.state_hash(), initial);
        assert_eq!(t.accumulator, 0.0);
    }

    #[test]
    fn paused_can_stop_and_stop_is_idempotent_at_initial_state() {
        let (sc, mut sim, mut t) = fresh();
        let initial = sim.state_hash();
        t.run();
        t.advance(&mut sim, 0.1, 1.0);
        t.pause();
        assert!(sim.tick() > 0);
        let tick_after_pause = sim.tick();
        assert_eq!(t.advance(&mut sim, 1.0, 1.0), 0);
        assert_eq!(sim.tick(), tick_after_pause);
        // Stop is reachable while paused and resets, unlike Pause.
        t.stop_and_reset(&mut sim, &sc).unwrap();
        assert_eq!(sim.tick(), 0);
        assert_eq!(sim.state_hash(), initial);
        assert_eq!(t.state(), TransportState::Stopped);
        // Idempotent when already at tick 0.
        t.stop_and_reset(&mut sim, &sc).unwrap();
        assert_eq!(sim.tick(), 0);
        assert_eq!(sim.state_hash(), initial);
    }

    #[test]
    fn step_advances_exactly_one_when_paused_or_stopped() {
        let (_, mut sim, mut t) = fresh();
        // From stopped: one step -> tick 1, paused.
        assert!(t.step(&mut sim));
        assert_eq!(sim.tick(), 1);
        assert_eq!(t.state(), TransportState::Paused);
        // From paused: another step -> tick 2.
        assert!(t.step(&mut sim));
        assert_eq!(sim.tick(), 2);
        // While running: step does nothing.
        t.run();
        assert!(!t.step(&mut sim));
        assert_eq!(sim.tick(), 2);
        t.pause();
        assert!(t.step(&mut sim));
        assert_eq!(sim.tick(), 3);
    }

    #[test]
    fn arrow_key_mapping_requires_paused_and_pointer_in_viewport() {
        for arrow in [StepArrow::Right, StepArrow::Up] {
            assert_eq!(
                arrow_step_action(TransportState::Paused, true, arrow),
                ArrowStepAction::Forward
            );
            for state in [TransportState::Stopped, TransportState::Running] {
                assert_eq!(
                    arrow_step_action(state, true, arrow),
                    ArrowStepAction::None
                );
            }
            assert_eq!(
                arrow_step_action(TransportState::Paused, false, arrow),
                ArrowStepAction::None
            );
        }
        for arrow in [StepArrow::Left, StepArrow::Down] {
            assert_eq!(
                arrow_step_action(TransportState::Paused, true, arrow),
                ArrowStepAction::Back
            );
            for state in [TransportState::Stopped, TransportState::Running] {
                assert_eq!(
                    arrow_step_action(state, true, arrow),
                    ArrowStepAction::None
                );
            }
            assert_eq!(
                arrow_step_action(TransportState::Paused, false, arrow),
                ArrowStepAction::None
            );
        }
    }

    #[test]
    fn step_history_restores_exact_states_and_is_bounded() {
        let sc = scenario();
        let mut sim = sc.build().unwrap();
        let h0 = sim.state_hash();
        let mut history = StepHistory::new();
        history.push_state(sim.capture_state());
        sim.step();
        let h1 = sim.state_hash();
        assert_ne!(h0, h1);
        history.push_state(sim.capture_state());
        sim.step();
        let h2 = sim.state_hash();
        assert_eq!(sim.tick(), 2);

        // Step back restores tick 1's exact hash.
        let s1 = history.pop_state().unwrap();
        assert_eq!(s1.tick(), 1);
        sim.restore_state(&s1);
        assert_eq!(sim.tick(), 1);
        assert_eq!(sim.state_hash(), h1);
        // Forward again from the restored state reaches the same tick-2 hash.
        history.push_state(sim.capture_state());
        sim.step();
        assert_eq!(sim.tick(), 2);
        assert_eq!(sim.state_hash(), h2);
        // Back twice more reaches tick 0's initial hash.
        let _ = history.pop_state();
        sim.restore_state(&history.pop_state().unwrap());
        assert_eq!(sim.tick(), 0);
        assert_eq!(sim.state_hash(), h0);
        assert!(history.is_empty());
        assert!(history.pop_state().is_none());

        // Buffer bound keeps only the most recent 128 states.
        let mut bounded = StepHistory::new();
        let mut sim2 = sc.build().unwrap();
        for _ in 0..200 {
            bounded.push_state(sim2.capture_state());
            sim2.step();
        }
        assert_eq!(bounded.len(), STEP_HISTORY_LIMIT);
        assert_eq!(bounded.oldest_tick(), Some(72));
        assert_eq!(bounded.newest_tick(), Some(199));
        bounded.clear();
        assert!(bounded.is_empty());
        assert!(bounded.pop_state().is_none());
        // Restored state has an empty event buffer.
        let mut sim3 = sc.build().unwrap();
        let state = sim3.capture_state();
        sim3.restore_state(&state);
        assert!(sim3.events().is_empty());
    }

    #[test]
    fn top_bar_buttons_match_transport_state() {
        let mut t = Transport::new(true);
        assert_eq!(
            t.top_bar_buttons(),
            vec![
                TransportButton::Run,
                TransportButton::Stop,
                TransportButton::Step,
                TransportButton::Reset
            ]
        );
        t.run();
        assert_eq!(
            t.top_bar_buttons(),
            vec![
                TransportButton::Pause,
                TransportButton::Stop,
                TransportButton::Reset
            ]
        );
        t.pause();
        assert_eq!(
            t.top_bar_buttons(),
            vec![
                TransportButton::Run,
                TransportButton::Stop,
                TransportButton::Step,
                TransportButton::Reset
            ]
        );
        assert!(t.step(&mut fresh().1));
        assert_eq!(t.state(), TransportState::Paused);
    }

    #[test]
    fn reset_rebuilds_sim_without_changing_transport_state() {
        let (sc, mut sim, mut t) = fresh();
        let initial = sim.state_hash();
        t.run();
        t.advance(&mut sim, 0.1, 1.0);
        let tick = sim.tick();
        assert!(tick > 0);
        reset_sim(&sc, &mut sim).unwrap();
        assert_eq!(sim.tick(), 0);
        assert_eq!(sim.state_hash(), initial);
        assert!(t.is_running(), "Reset keeps running state");
        t.pause();
        t.advance(&mut sim, 0.1, 1.0);
        t.step(&mut sim);
        reset_sim(&sc, &mut sim).unwrap();
        assert_eq!(t.state(), TransportState::Paused, "Reset keeps paused state");
    }
}
