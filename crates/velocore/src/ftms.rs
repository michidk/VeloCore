//! The Fitness Machine Service (FTMS): Indoor Bike Data, the simulation command and the control point. Pure functions.

use uuid::Uuid;

use crate::limits::{self, bounded};
use crate::sig;

pub const SERVICE: Uuid = sig(0x1826);
pub const FEATURE: Uuid = sig(0x2acc);
pub const INDOOR_BIKE_DATA: Uuid = sig(0x2ad2);
pub const SUPPORTED_POWER_RANGE: Uuid = sig(0x2ad8);
pub const CONTROL_POINT: Uuid = sig(0x2ad9);

pub const OP_REQUEST_CONTROL: u8 = 0x00;
pub const OP_SET_POWER: u8 = 0x05;
pub const OP_START: u8 = 0x07;
pub const OP_SET_SIMULATION: u8 = 0x11;
pub const OP_RESPONSE: u8 = 0x80;
pub const RESULT_SUCCESS: u8 = 0x01;
pub const RESULT_CONTROL_NOT_PERMITTED: u8 = 0x05;

/// Virtual road control, distinct from a host's structured workout target.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ControlMode {
	#[default]
	Sim = 0,
	Erg = 1,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlTarget {
	Simulation(Target),
	Power(f64),
}
impl ControlTarget {
	pub fn mode(self) -> ControlMode {
		match self {
			Self::Simulation(_) => ControlMode::Sim,
			Self::Power(_) => ControlMode::Erg,
		}
	}
	pub fn neutral(mode: ControlMode) -> Self {
		match mode {
			ControlMode::Sim => Self::Simulation(Target::NEUTRAL),
			ControlMode::Erg => Self::Power(0.0),
		}
	}
}

/// FTMS target-setting feature bits. A truncated value never implies support.
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct Capabilities {
	pub simulation: bool,
	pub target_power: bool,
}
impl Capabilities {
	pub fn parse(feature: &[u8]) -> Option<Self> {
		let targets = u32::from_le_bytes(feature.get(4..8)?.try_into().ok()?);
		Some(Self {
			simulation: targets & (1 << 13) != 0,
			target_power: targets & (1 << 3) != 0,
		})
	}
}

/// The trainer's advertised power limits and increment, in watts.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct PowerRange {
	pub minimum: i16,
	pub maximum: i16,
	pub increment: u16,
}
impl PowerRange {
	pub fn parse(bytes: &[u8]) -> Option<Self> {
		let b: [u8; 6] = bytes.try_into().ok()?;
		let value = Self {
			minimum: i16::from_le_bytes([b[0], b[1]]).max(0),
			maximum: i16::from_le_bytes([b[2], b[3]]),
			increment: u16::from_le_bytes([b[4], b[5]]),
		};
		(value.maximum >= value.minimum && value.increment > 0).then_some(value)
	}
	pub fn quantize(self, watts: f64) -> i16 {
		let watts = if watts.is_finite() { watts } else { 0.0 };
		let steps = ((watts.clamp(self.minimum as f64, self.maximum as f64) - self.minimum as f64) / self.increment as f64).round();
		let max_steps = (self.maximum as i32 - self.minimum as i32) / self.increment as i32;
		(self.minimum as i32 + (steps as i32).clamp(0, max_steps) * self.increment as i32) as i16
	}
}

pub fn encode_power(watts: i16) -> [u8; 3] {
	let [a, b] = watts.to_le_bytes();
	[OP_SET_POWER, a, b]
}

/// One decoded Indoor Bike Data notification. Absent fields are `None`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct IndoorBikeData {
	pub speed_kmh: Option<f64>,
	pub cadence_rpm: Option<f64>,
	pub power_watts: Option<i32>,
	pub resistance_level: Option<i32>,
	pub heart_rate: Option<i32>,
}

impl IndoorBikeData {
	/// Returns `None` if the payload is truncated or otherwise not a valid Indoor Bike Data value.
	pub fn parse(data: &[u8]) -> Option<Self> {
		let mut r = Reader(data);
		let flags = r.u16()?;
		let has = |bit: u16| flags & (1 << bit) != 0;
		let mut out = IndoorBikeData::default();
		// Bit 0 is inverted by the spec: the speed field is present when it is NOT set.
		if !has(0) {
			out.speed_kmh = Some(r.u16()? as f64 * 0.01);
		}
		if has(1) {
			r.skip(2)?;
		}
		if has(2) {
			out.cadence_rpm = Some(r.u16()? as f64 * 0.5);
		}
		if has(3) {
			r.skip(2)?;
		}
		if has(4) {
			r.skip(3)?;
		}
		if has(5) {
			out.resistance_level = Some(r.u16()? as i16 as i32);
		}
		if has(6) {
			out.power_watts = Some(r.u16()? as i16 as i32);
		}
		if has(7) {
			r.skip(2)?;
		}
		if has(8) {
			r.skip(5)?;
		}
		if has(9) {
			out.heart_rate = Some(r.u8()? as i32);
		}
		// Metabolic equivalent, elapsed and remaining time are not used.
		Some(out)
	}
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
	fn skip(&mut self, n: usize) -> Option<()> {
		self.0 = self.0.get(n..)?;
		Some(())
	}
	fn u8(&mut self) -> Option<u8> {
		let v = *self.0.first()?;
		self.skip(1)?;
		Some(v)
	}
	fn u16(&mut self) -> Option<u16> {
		let v = u16::from_le_bytes([*self.0.first()?, *self.0.get(1)?]);
		self.skip(2)?;
		Some(v)
	}
}

/// Latest trainer values with the time they arrived, in milliseconds of the caller's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrainerTelemetry {
	pub received_at_ms: u64,
	pub power_watts: i32,
	pub cadence_rpm: Option<f64>,
	pub speed_kmh: Option<f64>,
	pub resistance_level: Option<i32>,
	pub heart_rate: Option<i32>,
}

impl TrainerTelemetry {
	/// Trainers normally notify at 1 Hz or faster; silence for this long means the value is stale.
	pub const STALE_AFTER_MS: u64 = 3_000;

	pub fn is_fresh(&self, now_ms: u64) -> bool {
		now_ms.saturating_sub(self.received_at_ms) <= Self::STALE_AFTER_MS
	}

	/// Merges new data over old; fields a notification omits keep their last known value.
	pub fn merge(previous: Option<&Self>, data: &IndoorBikeData, now_ms: u64) -> Self {
		TrainerTelemetry {
			received_at_ms: now_ms,
			power_watts: data.power_watts.map(|p| p.max(0)).or(previous.map(|p| p.power_watts)).unwrap_or(0),
			cadence_rpm: data.cadence_rpm.or(previous.and_then(|p| p.cadence_rpm)),
			speed_kmh: data.speed_kmh.or(previous.and_then(|p| p.speed_kmh)),
			resistance_level: data.resistance_level.or(previous.and_then(|p| p.resistance_level)),
			heart_rate: data.heart_rate.or(previous.and_then(|p| p.heart_rate)),
		}
	}
}

/// What the trainer is asked to simulate: a grade in percent and a rolling resistance coefficient.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
	pub grade_percent: f64,
	pub crr: f64,
}

impl Target {
	pub const NEUTRAL: Target = Target {
		grade_percent: 0.0,
		crr: limits::DEFAULT_CRR,
	};
}

/// Turns what the vehicle feels in the game into a safe trainer target.
///
/// `gradient` is rise over run (0.1 = 10 %), `slope_scale` the vehicle's slope force scaling, and `intensity` the user
/// setting: 0 turns the effect off, 1 matches the game, 2 doubles it.
pub fn target(gradient: f64, rolling_resistance: f64, slope_scale: f64, intensity: f64) -> Target {
	let k = intensity.clamp(limits::MIN_INTENSITY, limits::MAX_INTENSITY);
	let k = if k.is_nan() { 0.0 } else { k };
	let grade = gradient * 100.0 * slope_scale * k;
	let crr = rolling_resistance * k;
	Target {
		grade_percent: bounded(grade, limits::MIN_GRADE_PERCENT, limits::MAX_GRADE_PERCENT, 0.0),
		crr: bounded(crr, 0.0, limits::MAX_CRR, 0.0),
	}
}

/// Java's `Math.round`, so the bytes match what the original implementation sent.
fn round(value: f64) -> i32 {
	(value + 0.5).floor() as i32
}

/// The Set Indoor Bike Simulation Parameters command: wind speed 0, then grade, rolling and wind resistance.
pub fn encode_simulation(target: Target) -> [u8; 7] {
	let grade = round(target.grade_percent * 100.0) as i16;
	let crr = round(target.crr / limits::CRR_RESOLUTION).clamp(0, 255) as u8;
	let cw = round(limits::WIND_RESISTANCE / limits::WIND_RESOLUTION).clamp(0, 255) as u8;
	let [g0, g1] = grade.to_le_bytes();
	[OP_SET_SIMULATION, 0, 0, g0, g1, crr, cw]
}

/// The target a simulation command carries, as the trainer will understand it.
pub fn decode_simulation(bytes: &[u8; 7]) -> Target {
	Target {
		grade_percent: i16::from_le_bytes([bytes[3], bytes[4]]) as f64 / 100.0,
		crr: bytes[5] as f64 * limits::CRR_RESOLUTION,
	}
}

/// Whether the Fitness Machine Feature value says Indoor Bike Simulation Parameters are supported (target setting
/// feature bit 13). `None` when the value is too short.
pub fn simulation_supported(feature: &[u8]) -> Option<bool> {
	let targets = u32::from_le_bytes(feature.get(4..8)?.try_into().ok()?);
	Some(targets >> 13 & 1 != 0)
}

/// A control point indication: the request op code it answers and its result code.
pub fn parse_response(data: &[u8]) -> Option<(u8, u8)> {
	match data {
		[OP_RESPONSE, op, result, ..] => Some((*op, *result)),
		_ => None,
	}
}

pub fn result_name(result: u8) -> &'static str {
	match result {
		1 => "Success",
		2 => "Opcode unsupported",
		3 => "Invalid parameter",
		4 => "Operation failed",
		5 => "Control not permitted",
		_ => "Unknown result",
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn indoor_bike_data() {
		// Flags: cadence (bit 2) and power (bit 6); speed present because bit 0 is clear.
		let data = [0x44, 0x00, 0xE8, 0x03, 0xB4, 0x00, 0xFA, 0x00];
		let parsed = IndoorBikeData::parse(&data).unwrap();
		assert_eq!(parsed.speed_kmh, Some(10.0));
		assert_eq!(parsed.cadence_rpm, Some(90.0));
		assert_eq!(parsed.power_watts, Some(250));
		assert_eq!(IndoorBikeData::parse(&data[..5]), None);
		assert_eq!(IndoorBikeData::parse(&[0x01]), None);
		// Heart rate after every skipped field.
		let all = [0x83, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x8C];
		assert_eq!(IndoorBikeData::parse(&all).unwrap().heart_rate, Some(140));
	}

	#[test]
	fn telemetry_merge_keeps_omitted_fields() {
		let first = TrainerTelemetry::merge(
			None,
			&IndoorBikeData {
				cadence_rpm: Some(80.0),
				power_watts: Some(-5),
				..Default::default()
			},
			0,
		);
		assert_eq!(first.power_watts, 0);
		let second = TrainerTelemetry::merge(
			Some(&first),
			&IndoorBikeData {
				speed_kmh: Some(30.0),
				..Default::default()
			},
			100,
		);
		assert_eq!((second.cadence_rpm, second.speed_kmh), (Some(80.0), Some(30.0)));
		assert!(second.is_fresh(3_100) && !second.is_fresh(3_101));
	}

	#[test]
	fn simulation_bytes() {
		let bytes = encode_simulation(Target {
			grade_percent: -1.25,
			crr: 0.004,
		});
		assert_eq!(bytes, [0x11, 0, 0, 0x83, 0xff, 40, 51]);
		assert_eq!(
			decode_simulation(&bytes),
			Target {
				grade_percent: -1.25,
				crr: 0.004
			}
		);
	}

	#[test]
	fn simulation_target_is_limited() {
		assert_eq!(
			target(1.0, 1.0, 1.0, 5.0),
			Target {
				grade_percent: 15.0,
				crr: limits::MAX_CRR
			}
		);
		assert_eq!(
			target(f64::NAN, f64::INFINITY, 1.0, 1.0),
			Target {
				grade_percent: 0.0,
				crr: 0.0
			}
		);
		assert_eq!(target(0.05, 0.004, 0.5, 0.0).grade_percent, 0.0);
	}

	#[test]
	fn features_and_responses() {
		assert_eq!(simulation_supported(&[0, 0, 0, 0, 0, 0x20, 0, 0]), Some(true));
		assert_eq!(simulation_supported(&[0, 0, 0, 0, 0xff, 0xdf, 0, 0]), Some(false));
		assert_eq!(simulation_supported(&[0; 7]), None);
		assert_eq!(parse_response(&[0x80, 0x11, 0x01]), Some((0x11, 1)));
		assert_eq!(parse_response(&[0x11, 0x11, 0x01]), None);
	}
}

#[cfg(test)]
mod erg_tests {
	use super::*;
	#[test]
	fn capability_bits_and_power_range() {
		let sim = Capabilities::parse(&[0, 0, 0, 0, 0, 0x20, 0, 0]).unwrap();
		assert!(sim.simulation && !sim.target_power);
		let erg = Capabilities::parse(&[0, 0, 0, 0, 8, 0, 0, 0]).unwrap();
		assert!(!erg.simulation && erg.target_power);
		assert!(Capabilities::parse(&[0; 7]).is_none());
		let range = PowerRange::parse(&[50, 0, 0xD0, 0x07, 5, 0]).unwrap();
		assert_eq!(range.quantize(233.0), 235);
		assert_eq!(range.quantize(-5.0), 50);
		assert_eq!(range.quantize(3000.0), 2000);
		assert!(PowerRange::parse(&[0; 6]).is_none());
		assert_eq!(encode_power(250), [5, 250, 0]);
	}
}
