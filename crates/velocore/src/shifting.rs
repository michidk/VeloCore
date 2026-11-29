//! Validated virtual gears and a shared road-power model for FTMS SIM and dynamic ERG.

use serde::{Deserialize, Serialize};

use crate::ftms::Target;
use crate::limits::{self, bounded};

const PRESET_GEAR_COUNT: i32 = 12;
/// Air density the vehicle's drag area is multiplied with to get a wind resistance coefficient in kg/m.
pub const AIR_DENSITY: f64 = 1.225;

/// The lowest and highest virtual ratio; the gears in between are spaced evenly on a geometric curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum GearRange {
	Standard = 0,
	#[default]
	Compact = 1,
	Wide = 2,
	OneBy = 3,
}

impl GearRange {
	pub const ALL: [GearRange; 4] = [GearRange::Standard, GearRange::Compact, GearRange::Wide, GearRange::OneBy];

	pub fn bounds(self) -> (f64, f64) {
		match self {
			GearRange::Standard => (0.75, 5.49),
			GearRange::Compact => (1.0, 4.0),
			GearRange::Wide => (0.5, 6.5),
			GearRange::OneBy => (2.2, 4.2),
		}
	}

	pub fn from_u8(value: u8) -> GearRange {
		GearRange::ALL.get(value as usize).copied().unwrap_or_default()
	}
}

/// Ratio of a gear, 1..=[`PRESET_GEAR_COUNT`], with the same step between every pair of neighbours.
pub fn ratio(gear: i32, range: GearRange) -> f64 {
	let (lowest, highest) = range.bounds();
	let position = (gear.clamp(1, PRESET_GEAR_COUNT) - 1) as f64 / (PRESET_GEAR_COUNT - 1) as f64;
	lowest * (highest / lowest).powf(position)
}

/// A stopped trainer cannot represent power as force; wait for positive measured speed.
pub fn telemetry_available(cadence_rpm: Option<f64>, trainer_speed_kmh: Option<f64>) -> bool {
	cadence_rpm.is_some_and(|c| c.is_finite() && c >= 0.0) && trainer_speed_kmh.is_some_and(|s| s.is_finite() && s > 0.0)
}

/// Virtual wheel speed in metres per second, derived only from measured crank cadence.
pub fn virtual_speed(cadence_rpm: f64, virtual_ratio: f64, circumference_m: f64) -> f64 {
	bounded(cadence_rpm, 0.0, 250.0, 0.0) / 60.0
		* bounded(virtual_ratio, 0.1, 100.0, limits::DEFAULT_GEAR_RATIO)
		* bounded(
			circumference_m,
			limits::MIN_WHEEL_CIRCUMFERENCE_M,
			limits::MAX_WHEEL_CIRCUMFERENCE_M,
			limits::DEFAULT_WHEEL_CIRCUMFERENCE_M,
		)
}

fn grade(percent: f64) -> f64 {
	bounded(percent, limits::MIN_GRADE_PERCENT, limits::MAX_GRADE_PERCENT, 0.0)
}

/// The rider and vehicle the virtual road is computed for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Road {
	pub circumference_m: f64,
	pub mass_kg: f64,
	/// The coefficient the trainer was given (kg/m), which it applies to its own flywheel speed.
	pub wind_resistance: f64,
	/// The vehicle's drag area for the virtual road, or 0 to use `wind_resistance` there too.
	pub drag_area_m2: f64,
}

/// Nonnegative virtual road power in watts, shared by SIM and dynamic ERG.
pub fn road_power(road: Target, virtual_ratio: f64, cadence_rpm: f64, rider: Road) -> f64 {
	let wind = bounded(rider.wind_resistance, 0.0, limits::MAX_WIND_RESISTANCE, limits::WIND_RESISTANCE);
	let road_wind = if rider.drag_area_m2 > 0.0 && rider.drag_area_m2.is_finite() {
		(AIR_DENSITY * rider.drag_area_m2).min(limits::MAX_WIND_RESISTANCE)
	} else {
		wind
	};
	let weight = bounded(rider.mass_kg, 40.0, 200.0, 85.0) * 9.81;
	let slope = grade(road.grade_percent) / 100.0;
	let rolling = bounded(road.crr, 0.0, limits::MAX_CRR, limits::DEFAULT_CRR);
	let v = virtual_speed(cadence_rpm, virtual_ratio, rider.circumference_m);
	let force = weight * (slope + rolling) / (1.0 + slope * slope).sqrt() + 0.5 * road_wind * v * v;
	force.max(0.0) * v
}

/// Matches virtual road power at the trainer's measured speed. Cadence sets virtual wheel speed independently of the
/// real cassette gear. FTMS supplies rolling and air resistance, so those are subtracted before solving for the grade.
/// Missing cadence or speed leaves the plain road target in effect; no drivetrain telemetry is guessed.
pub fn target(road: Target, virtual_ratio: f64, cadence_rpm: Option<f64>, trainer_speed_kmh: Option<f64>, rider: Road) -> Target {
	let (Some(cadence), Some(speed_kmh)) = (cadence_rpm, trainer_speed_kmh) else {
		return road;
	};
	if !telemetry_available(cadence_rpm, trainer_speed_kmh) {
		return road;
	}
	let wind = bounded(rider.wind_resistance, 0.0, limits::MAX_WIND_RESISTANCE, limits::WIND_RESISTANCE);
	let speed = speed_kmh / 3.6;
	let weight = bounded(rider.mass_kg, 40.0, 200.0, 85.0) * 9.81;
	let rolling = bounded(road.crr, 0.0, limits::MAX_CRR, limits::DEFAULT_CRR);
	let desired_power = road_power(road, virtual_ratio, cadence, rider);
	let desired_force = desired_power / speed;
	// Solve sin(angle) + Crr*cos(angle) = (desiredForce - aeroForce) / weight.
	let gravity_and_rolling = (desired_force - 0.5 * wind * speed * speed) / weight;
	let angle = bounded(gravity_and_rolling / (1.0 + rolling * rolling).sqrt(), -0.99, 0.99, 0.0).asin() - rolling.atan();
	Target {
		grade_percent: grade(angle.tan() * 100.0),
		crr: rolling,
	}
}

/// An ordered drivetrain configuration. Construction and deserialization enforce its invariants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "GearConfigData", into = "GearConfigData")]
pub struct GearConfig {
	ratios: Vec<f64>,
	starting_gear: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GearConfigData {
	ratios: Vec<f64>,
	starting_gear: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GearConfigError;

impl std::fmt::Display for GearConfigError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("use 1..64 strictly increasing finite ratios in 0.1..100 and a starting gear in 1..=count")
	}
}
impl std::error::Error for GearConfigError {}

impl GearConfig {
	pub fn new(ratios: Vec<f64>, starting_gear: i32) -> Result<Self, GearConfigError> {
		if ratios.is_empty()
			|| ratios.len() > 64
			|| !(1..=ratios.len() as i32).contains(&starting_gear)
			|| ratios.iter().any(|r| !r.is_finite() || !(0.1..=100.0).contains(r))
			|| ratios.windows(2).any(|r| r[0] >= r[1])
		{
			return Err(GearConfigError);
		}
		Ok(Self { ratios, starting_gear })
	}
	pub fn ratios(&self) -> &[f64] {
		&self.ratios
	}
	pub fn starting_gear(&self) -> i32 {
		self.starting_gear
	}
	pub fn ratio(&self, gear: i32) -> f64 {
		self.ratios[(gear.clamp(1, self.ratios.len() as i32) - 1) as usize]
	}
}

impl Default for GearConfig {
	fn default() -> Self {
		Self::new((1..=PRESET_GEAR_COUNT).map(|g| ratio(g, GearRange::Compact)).collect(), 6).unwrap()
	}
}
impl TryFrom<GearConfigData> for GearConfig {
	type Error = GearConfigError;
	fn try_from(data: GearConfigData) -> Result<Self, Self::Error> {
		Self::new(data.ratios, data.starting_gear)
	}
}
impl From<GearConfig> for GearConfigData {
	fn from(config: GearConfig) -> Self {
		Self {
			ratios: config.ratios,
			starting_gear: config.starting_gear,
		}
	}
}

/// The current virtual gear, clamped to the configured drivetrain.
#[derive(Debug, Clone, PartialEq)]
pub struct Gearbox {
	pub gear: i32,
	config: GearConfig,
}
impl Default for Gearbox {
	fn default() -> Self {
		Self::new(GearConfig::default())
	}
}
impl Gearbox {
	pub fn new(config: GearConfig) -> Self {
		Self {
			gear: config.starting_gear(),
			config,
		}
	}
	pub fn configure(&mut self, config: GearConfig) -> bool {
		if self.config == config {
			return false;
		}
		*self = Self::new(config);
		true
	}
	pub fn shift(&mut self, delta: i32) -> bool {
		self.set(self.gear.saturating_add(delta))
	}
	pub fn set(&mut self, gear: i32) -> bool {
		let next = gear.clamp(1, self.config.ratios.len() as i32);
		let changed = next != self.gear;
		self.gear = next;
		changed
	}
	pub fn ratio(&self) -> f64 {
		self.config.ratio(self.gear)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const RIDER: Road = Road {
		circumference_m: 2.1,
		mass_kg: 85.0,
		wind_resistance: 0.51,
		drag_area_m2: 0.0,
	};
	const FLAT: Target = Target {
		grade_percent: 0.0,
		crr: 0.004,
	};

	fn compact(road: Target, gear: i32, cadence: f64, speed_ms: f64) -> Target {
		target(road, ratio(gear, GearRange::Compact), Some(cadence), Some(speed_ms * 3.6), RIDER)
	}

	fn power(t: Target, speed: f64) -> f64 {
		let slope = t.grade_percent / 100.0;
		(85.0 * 9.81 * (slope + t.crr) / (1.0 + slope * slope).sqrt() + 0.5 * 0.51 * speed * speed) * speed
	}

	fn near(actual: f64, expected: f64) {
		assert!((actual - expected).abs() < 1e-7, "expected {expected}, got {actual}");
	}

	#[test]
	fn matching_speed_keeps_the_road_grade() {
		for g in [0.0, 5.0, 12.0] {
			let road = Target {
				grade_percent: g,
				crr: 0.004,
			};
			let matching = virtual_speed(90.0, ratio(6, GearRange::Compact), 2.1);
			near(compact(road, 6, 90.0, matching).grade_percent, g);
			let mut previous = -11.0;
			for gear in 1..=12 {
				let actual = compact(road, gear, 90.0, 10.0).grade_percent;
				assert!(actual >= previous, "higher gear must not reduce uphill/flat load");
				previous = actual;
			}
		}
	}

	#[test]
	fn gear_power_range() {
		let low = power(compact(FLAT, 1, 90.0, 10.0), 10.0);
		let high = power(compact(FLAT, 12, 90.0, 10.0), 10.0);
		assert!(low > 15.0 && low < 25.0, "gear 1 at 90 rpm should demand about 18 W, got {low}");
		assert!(
			high > 500.0 && high < 600.0,
			"gear 12 at 90 rpm should demand about 550 W, got {high}"
		);
	}

	#[test]
	fn drag_area() {
		let with = |cda: f64| {
			target(
				FLAT,
				ratio(9, GearRange::Compact),
				Some(90.0),
				Some(36.0),
				Road {
					drag_area_m2: cda,
					..RIDER
				},
			)
		};
		assert!(
			power(with(0.30), 10.0) < power(with(0.0), 10.0),
			"a slipperier vehicle must demand less"
		);
		near(with(f64::NAN).grade_percent, with(0.0).grade_percent);
	}

	#[test]
	fn ranges_are_geometric() {
		for range in GearRange::ALL {
			let (lowest, highest) = range.bounds();
			near(ratio(1, range), lowest);
			near(ratio(12, range), highest);
			let step = ratio(2, range) / ratio(1, range);
			for gear in 2..=12 {
				near(ratio(gear, range) / ratio(gear - 1, range), step);
			}
		}
		near(ratio(0, GearRange::Compact), 1.0);
		near(ratio(99, GearRange::Wide), 6.5);
	}

	#[test]
	fn power_follows_cadence_not_trainer_speed() {
		for gear in [1, 6, 9] {
			for speed in [6.0, 8.0, 12.0] {
				near(
					power(compact(FLAT, gear, 90.0, speed), speed),
					power(compact(FLAT, gear, 90.0, 10.0), 10.0),
				);
			}
		}
		assert!(power(compact(FLAT, 6, 100.0, 10.0), 10.0) > power(compact(FLAT, 6, 60.0, 10.0), 10.0));
		near(power(compact(FLAT, 12, 0.0, 10.0), 10.0), 0.0);
	}

	#[test]
	fn descents_stay_descents() {
		for gear in 1..=12 {
			for speed in [3.0, 10.0, 15.0] {
				let down = compact(
					Target {
						grade_percent: -10.0,
						crr: 0.004,
					},
					gear,
					90.0,
					speed,
				);
				assert!(down.grade_percent < 0.0);
				near(power(down, speed), 0.0);
			}
		}
	}

	#[test]
	fn missing_telemetry_uses_the_road() {
		let r = ratio(12, GearRange::Compact);
		for cadence in [None, Some(f64::NAN), Some(-1.0), Some(f64::INFINITY)] {
			assert_eq!(target(FLAT, r, cadence, Some(36.0), RIDER), FLAT);
		}
		for speed in [None, Some(0.0), Some(-1.0), Some(f64::NAN), Some(f64::INFINITY)] {
			assert_eq!(target(FLAT, r, Some(90.0), speed, RIDER), FLAT);
		}
	}

	#[test]
	fn invalid_and_extreme_input() {
		near(virtual_speed(80.0, 2.5, 2.1), 7.0);
		let invalid = target(
			Target {
				grade_percent: f64::NAN,
				crr: f64::NAN,
			},
			ratio(999, GearRange::Compact),
			Some(90.0),
			Some(36.0),
			Road {
				circumference_m: f64::NAN,
				mass_kg: f64::NAN,
				wind_resistance: f64::NAN,
				drag_area_m2: 0.0,
			},
		);
		assert!(invalid.grade_percent.is_finite());
		assert_eq!(
			compact(
				Target {
					grade_percent: 15.0,
					crr: 0.0255
				},
				12,
				250.0,
				3.0
			)
			.grade_percent,
			15.0
		);
	}

	#[test]
	fn gearbox() {
		let mut gears = Gearbox::default();
		assert!(gears.shift(1) && gears.gear == 7);
		assert!(!gears.set(7));
		assert!(gears.shift(100) && gears.gear == 12 && !gears.shift(1));
		near(gears.ratio(), 4.0);
	}
}

#[cfg(test)]
mod configuration_tests {
	use super::*;
	#[test]
	fn rejects_invalid_gear_lists_and_starting_gears() {
		for ratios in [
			vec![],
			vec![2.0, 1.0],
			vec![1.0, 1.0],
			vec![f64::NAN],
			vec![f64::INFINITY],
			vec![0.0],
			vec![100.1],
			vec![1.0; 65],
		] {
			assert!(GearConfig::new(ratios, 1).is_err());
		}
		for start in [0, -1, 4] {
			assert!(GearConfig::new(vec![1.0, 2.0, 3.0], start).is_err());
		}
		let config = GearConfig::new(vec![0.5, 1.1, 2.7], 2).unwrap();
		let mut gears = Gearbox::new(config.clone());
		assert_eq!(gears.ratio(), 1.1);
		gears.shift(i32::MAX);
		assert_eq!(gears.gear, 3);
		assert!(!gears.configure(config));
		assert_eq!(gears.gear, 3);
		gears.shift(i32::MIN);
		assert_eq!(gears.ratio(), 0.5);
		assert!(serde_json::from_str::<GearConfig>(r#"{"ratios":[2,1],"starting_gear":1}"#).is_err());
	}
	#[test]
	fn sim_matches_shared_road_power_at_multiple_trainer_speeds() {
		let road = Target {
			grade_percent: 2.0,
			crr: 0.004,
		};
		let rider = Road {
			circumference_m: 2.1,
			mass_kg: 85.0,
			wind_resistance: 0.51,
			drag_area_m2: 0.3,
		};
		let expected = road_power(road, 2.0, 90.0, rider);
		for speed in [6.0_f64, 8.0, 12.0] {
			let sim = target(road, 2.0, Some(90.0), Some(speed * 3.6), rider);
			let slope = sim.grade_percent / 100.0;
			let actual = (85.0 * 9.81 * (slope + sim.crr) / (1.0 + slope * slope).sqrt() + 0.5 * 0.51 * speed * speed) * speed;
			assert!((actual - expected).abs() < 1e-6);
		}
	}
}
