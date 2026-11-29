//! Heart rate and cycling power sensors, and which source supplies the rider's power and heart rate.

use uuid::Uuid;

use crate::ftms::TrainerTelemetry;
use crate::sig;

pub const HEART_RATE_SERVICE: Uuid = sig(0x180d);
pub const HEART_RATE_MEASUREMENT: Uuid = sig(0x2a37);
pub const CYCLING_POWER_SERVICE: Uuid = sig(0x1818);
pub const CYCLING_POWER_MEASUREMENT: Uuid = sig(0x2a63);

/// The beats per minute of a Heart Rate Measurement notification; `None` if the payload is truncated.
pub fn parse_heart_rate(data: &[u8]) -> Option<i32> {
	// Flags are uint8 at byte 0; bit 0 says whether the value is uint8 or little-endian uint16 after it.
	match data {
		[flags, value, ..] if flags & 1 == 0 => Some(*value as i32),
		[_, low, high, ..] => Some(u16::from_le_bytes([*low, *high]) as i32),
		_ => None,
	}
}

/// The instantaneous power of a Cycling Power Measurement notification; `None` if the payload is truncated.
pub fn parse_cycling_power(data: &[u8]) -> Option<i32> {
	// Flags are uint16 at bytes 0-1; instantaneous power is always sint16 at bytes 2-3.
	data.get(2..4).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32)
}

/// A sensor value with the time it arrived.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
	pub received_at_ms: u64,
	pub value: i32,
}

impl Reading {
	/// Straps notify about once per second and now and then skip one, so this is more forgiving than power.
	pub const HEART_RATE_STALE_MS: u64 = 5_000;
	/// Power meters normally notify at least once per second.
	pub const POWER_STALE_MS: u64 = 3_000;

	pub fn is_fresh(&self, now_ms: u64, stale_after_ms: u64) -> bool {
		now_ms.saturating_sub(self.received_at_ms) <= stale_after_ms
	}
}

/// External meter watts when available, otherwise the trainer's own estimate. Negative power never drives anything.
pub fn power(meter: Option<i32>, trainer: Option<&TrainerTelemetry>) -> Option<i32> {
	meter.map(|w| w.max(0)).or(trainer.map(|t| t.power_watts))
}

/// The strap's value when it is plausible, otherwise the heart rate the trainer relays. A strap without skin contact
/// reports 0, which is why an implausible strap value falls through to the trainer.
pub fn heart_rate(strap: Option<i32>, trainer: Option<&TrainerTelemetry>) -> Option<i32> {
	let plausible = |bpm: &i32| (30..=250).contains(bpm);
	strap.filter(plausible).or(trainer.and_then(|t| t.heart_rate).filter(plausible))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn trainer(heart: Option<i32>) -> TrainerTelemetry {
		TrainerTelemetry {
			received_at_ms: 10_000,
			power_watts: 220,
			cadence_rpm: Some(90.0),
			speed_kmh: Some(35.0),
			resistance_level: None,
			heart_rate: heart,
		}
	}

	#[test]
	fn heart_rate_decoding() {
		assert_eq!(parse_heart_rate(&[0, 72]), Some(72));
		assert_eq!(parse_heart_rate(&[0, 200]), Some(200));
		assert_eq!(parse_heart_rate(&[1, 0x2C, 0x01]), Some(300));
		assert_eq!(parse_heart_rate(&[0x10, 60, 0x20, 0x03]), Some(60));
		assert_eq!(parse_heart_rate(&[0]), None);
		assert_eq!(parse_heart_rate(&[1, 0x2C]), None);
		let strap = Reading {
			received_at_ms: 10_000,
			value: 72,
		};
		assert!(strap.is_fresh(15_000, Reading::HEART_RATE_STALE_MS) && !strap.is_fresh(15_001, Reading::HEART_RATE_STALE_MS));
	}

	#[test]
	fn heart_rate_source() {
		assert_eq!(heart_rate(Some(72), Some(&trainer(Some(150)))), Some(72));
		assert_eq!(heart_rate(None, Some(&trainer(Some(150)))), Some(150));
		assert_eq!(heart_rate(Some(72), None), Some(72));
		assert_eq!(heart_rate(None, Some(&trainer(None))), None);
		assert_eq!(heart_rate(None, None), None);
		assert_eq!(heart_rate(Some(0), Some(&trainer(Some(150)))), Some(150));
		assert_eq!(heart_rate(Some(0), None), None);
		assert_eq!(heart_rate(Some(300), None), None);
		assert_eq!(heart_rate(None, Some(&trainer(Some(0)))), None);
	}

	#[test]
	fn power_decoding_and_source() {
		assert_eq!(parse_cycling_power(&[0, 0, 0xFA, 0]), Some(250));
		assert_eq!(parse_cycling_power(&[0, 0, 0x9C, 0xFF]), Some(-100));
		assert_eq!(parse_cycling_power(&[0, 0, 1]), None);
		assert_eq!(power(Some(250), Some(&trainer(None))), Some(250));
		assert_eq!(power(Some(-100), None), Some(0));
		assert_eq!(power(None, Some(&trainer(None))), Some(220));
		assert_eq!(power(None, None), None);
		let meter = Reading {
			received_at_ms: 10_000,
			value: 250,
		};
		assert!(meter.is_fresh(13_000, Reading::POWER_STALE_MS) && !meter.is_fresh(13_001, Reading::POWER_STALE_MS));
	}
}
