//! Decides when the trainer gets a new target: smooths the grade, limits how often commands go out, resends an
//! unchanged target now and then, and returns the trainer to a flat road when riding stops. No I/O; the caller passes
//! a function that queues the target and says whether it was taken.

use crate::ftms::{self, ControlMode, ControlTarget, Target};
use crate::limits;
use crate::shifting::{self, Road};

/// Least time between two updates for a small change; one command in flight at a time still applies on top.
const MIN_INTERVAL_MS: u64 = 400;
/// Least time between two updates for a big change (a hill starting) or a gear change, so those are felt at once.
const URGENT_INTERVAL_MS: u64 = 150;
/// A grade change of at least this much since the last update is sent without waiting out the normal interval.
const URGENT_GRADE_STEP_PERCENT: f64 = 0.5;
const GRADE_DEADBAND_PERCENT: f64 = 0.1;
/// An unchanged target is sent again this often, so a trainer that dropped a command still ends up on it.
const REFRESH_MS: u64 = 5_000;
/// How far the grade filter advances on each update; the engine ticks at 20 Hz.
pub const TICK_SECONDS: f64 = 0.05;

/// What the host's vehicle feels this tick.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Ride {
	/// Rise over run under the vehicle (0.1 = 10 %).
	pub gradient: f64,
	pub rolling_resistance: f64,
	/// How strongly the game's physics scale slopes; the trainer feels the same scaled slope.
	pub slope_scale: f64,
	pub mass_kg: f64,
	/// 0 means unknown, so the trainer default is used for the virtual road.
	pub drag_area_m2: f64,
}

/// The user's resistance settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuning {
	pub mode: ControlMode,
	pub intensity: f64,
	pub grade_smoothing_s: f64,
	pub wheel_circumference_m: f64,
}

/// One first-order low-pass filter step: the smoothed value moves towards the measured one by `dt / (tau + dt)`, so a
/// steady new slope comes through by about two thirds after `tau` seconds and a short bump is mostly lost.
pub fn smooth(previous: f64, measured: f64, time_constant_s: f64, dt_s: f64) -> f64 {
	let tau = if time_constant_s.is_finite() {
		time_constant_s.max(0.0)
	} else {
		0.0
	};
	previous + (measured - previous) * (dt_s / (tau + dt_s))
}

#[derive(Debug)]
pub struct Pacer {
	applying: bool,
	smoothed: Option<f64>,
	last_sent_at: u64,
	last_sent: ControlTarget,
	last_ratio: f64,
}

impl Default for Pacer {
	fn default() -> Self {
		Pacer {
			applying: false,
			smoothed: None,
			last_sent_at: 0,
			last_sent: ControlTarget::Simulation(Target::NEUTRAL),
			last_ratio: 0.0,
		}
	}
}

impl Pacer {
	/// Whether the trainer currently holds a target from this pacer rather than a flat road.
	pub fn applying(&self) -> bool {
		self.applying
	}

	/// Forgets everything, for a new trainer connection.
	pub fn reset(&mut self) {
		*self = Pacer::default();
	}

	/// One tick. `ride` is `None` when nothing is ridden or resistance is off; `ratio` is the virtual gear ratio, or
	/// `None` without virtual shifting. `apply` queues a target and returns false when the trainer cannot take one now.
	#[allow(clippy::too_many_arguments)]
	pub fn tick(
		&mut self,
		now_ms: u64,
		ride: Option<&Ride>,
		tuning: &Tuning,
		ratio: Option<f64>,
		cadence_rpm: Option<f64>,
		trainer_speed_kmh: Option<f64>,
		apply: &mut dyn FnMut(ControlTarget) -> bool,
	) {
		let Some(ride) = ride else {
			// Keep asking until the trainer takes it, so a retry cooldown does not leave it on the last hill.
			if self.applying && !apply(ControlTarget::neutral(self.last_sent.mode())) {
				return;
			}
			self.applying = false;
			self.smoothed = None;
			return;
		};
		let raw = ftms::target(ride.gradient, ride.rolling_resistance, ride.slope_scale, tuning.intensity);
		let grade = match self.smoothed {
			Some(previous) => smooth(previous, raw.grade_percent, tuning.grade_smoothing_s, TICK_SECONDS),
			None => raw.grade_percent,
		};
		self.smoothed = Some(grade);
		let mut target = Target {
			grade_percent: grade,
			crr: raw.crr,
		};
		let ratio = ratio.filter(|r| r.is_finite() && *r > 0.0);
		let road = Road {
			circumference_m: tuning.wheel_circumference_m,
			mass_kg: ride.mass_kg,
			wind_resistance: limits::WIND_RESISTANCE,
			drag_area_m2: ride.drag_area_m2,
		};
		let target = match tuning.mode {
			ControlMode::Sim => {
				if let Some(r) = ratio {
					target = shifting::target(target, r, cadence_rpm, trainer_speed_kmh, road);
				}
				ControlTarget::Simulation(target)
			}
			ControlMode::Erg => {
				let cadence = cadence_rpm.filter(|c| c.is_finite() && *c >= 0.0).unwrap_or(0.0);
				ControlTarget::Power(shifting::road_power(
					target,
					ratio.unwrap_or(limits::DEFAULT_GEAR_RATIO),
					cadence,
					road,
				))
			}
		};
		let shifted = ratio.is_some_and(|r| r != self.last_ratio);
		let (step, changed, switched) = match (target, self.last_sent) {
			(ControlTarget::Simulation(next), ControlTarget::Simulation(last)) => {
				let step = (next.grade_percent - last.grade_percent).abs();
				(
					step,
					step >= GRADE_DEADBAND_PERCENT || (next.crr - last.crr).abs() >= limits::CRR_RESOLUTION,
					false,
				)
			}
			(ControlTarget::Power(next), ControlTarget::Power(last)) => {
				let difference = (next - last).abs();
				(difference / 10.0, difference >= 1.0, false)
			}
			_ => (1.0, true, true),
		};
		let urgent = shifted || step >= URGENT_GRADE_STEP_PERCENT;
		let since = now_ms.saturating_sub(self.last_sent_at);
		let due = switched || !self.applying || since >= if urgent { URGENT_INTERVAL_MS } else { MIN_INTERVAL_MS };
		if due && (changed || shifted || !self.applying || since >= REFRESH_MS) {
			// Not taken (initialising, unsupported or cooling down): try again next tick with fresh values.
			if !apply(target) {
				return;
			}
			self.last_sent = target;
			self.last_sent_at = now_ms;
			self.last_ratio = ratio.unwrap_or(0.0);
		}
		self.applying = true;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const TUNING: Tuning = Tuning {
		mode: ControlMode::Sim,
		intensity: 1.0,
		grade_smoothing_s: 0.0,
		wheel_circumference_m: 2.1,
	};
	const RIDE: Ride = Ride {
		gradient: 0.05,
		rolling_resistance: 0.004,
		slope_scale: 1.0,
		mass_kg: 85.0,
		drag_area_m2: 0.0,
	};

	#[test]
	fn smoothing() {
		assert_eq!(smooth(0.0, 10.0, 0.0, 0.05), 10.0);
		let mut steady = 0.0;
		for _ in 0..30 {
			steady = smooth(steady, 10.0, 1.5, 0.05);
		}
		assert!(steady > 6.0 && steady < 6.6, "two thirds after one time constant, got {steady}");
		let mut bump = 0.0;
		for _ in 0..4 {
			bump = smooth(bump, 10.0, 1.5, 0.05);
		}
		assert!(bump < 1.3);
		for _ in 0..40 {
			bump = smooth(bump, 0.0, 1.5, 0.05);
		}
		assert!(bump < 0.4);
		assert_eq!(smooth(0.0, 10.0, f64::NAN, 0.05), 10.0);
	}

	fn run(pacer: &mut Pacer, now: u64, ride: Option<&Ride>, ratio: Option<f64>, accept: bool) -> Vec<Target> {
		let mut sent = Vec::new();
		pacer.tick(now, ride, &TUNING, ratio, Some(90.0), Some(30.0), &mut |t| {
			if let ControlTarget::Simulation(t) = t {
				sent.push(t);
			}
			accept
		});
		sent
	}

	#[test]
	fn rate_limits_refreshes_and_returns_to_flat() {
		let mut pacer = Pacer::default();
		assert_eq!(run(&mut pacer, 0, Some(&RIDE), None, true)[0].grade_percent, 5.0);
		assert!(
			run(&mut pacer, 100, Some(&RIDE), None, true).is_empty(),
			"unchanged target is not resent at once"
		);
		let steeper = Ride { gradient: 0.052, ..RIDE };
		assert!(
			run(&mut pacer, 200, Some(&steeper), None, true).is_empty(),
			"a small change waits out the interval"
		);
		assert_eq!(run(&mut pacer, 400, Some(&steeper), None, true).len(), 1);
		let hill = Ride { gradient: 0.10, ..RIDE };
		assert!(run(&mut pacer, 500, Some(&hill), None, true).is_empty());
		assert_eq!(
			run(&mut pacer, 550, Some(&hill), None, true).len(),
			1,
			"a big step goes out after the urgent interval"
		);
		assert!(run(&mut pacer, 5_000, Some(&hill), None, true).is_empty());
		assert_eq!(
			run(&mut pacer, 5_550, Some(&hill), None, true).len(),
			1,
			"unchanged target is refreshed"
		);
		assert_eq!(run(&mut pacer, 5_600, None, None, false), vec![Target::NEUTRAL]);
		assert!(pacer.applying(), "a refused neutral is retried");
		assert_eq!(run(&mut pacer, 5_650, None, None, true), vec![Target::NEUTRAL]);
		assert!(!pacer.applying() && run(&mut pacer, 5_700, None, None, true).is_empty());
	}

	#[test]
	fn shifting_is_urgent_and_refusals_retry() {
		let mut pacer = Pacer::default();
		assert!(run(&mut pacer, 0, Some(&RIDE), Some(2.0), false).len() == 1 && !pacer.applying());
		assert_eq!(run(&mut pacer, 50, Some(&RIDE), Some(2.0), true).len(), 1);
		assert!(run(&mut pacer, 100, Some(&RIDE), Some(2.5), true).is_empty());
		assert_eq!(
			run(&mut pacer, 200, Some(&RIDE), Some(2.5), true).len(),
			1,
			"a shift goes out after the urgent interval"
		);
	}
}
