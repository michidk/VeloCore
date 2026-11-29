//! OpenBikeControl (https://github.com/OpenBikeControl/openbikecontrol-protocol): message encoding and decoding, and
//! the controls its button states add up to. Pure, no I/O.

use uuid::{Uuid, uuid};

pub const MDNS_TYPE: &str = "_openbikecontrol._tcp.local.";
pub const BLE_SERVICE: Uuid = uuid!("d273f680-d548-419d-b9d1-fa0472345229");
pub const BLE_BUTTON_STATE: Uuid = uuid!("d273f681-d548-419d-b9d1-fa0472345229");
pub const BLE_APP_INFO: Uuid = uuid!("d273f683-d548-419d-b9d1-fa0472345229");

pub const MSG_BUTTON_STATE: u8 = 0x01;
pub const MSG_DEVICE_STATUS: u8 = 0x02;
pub const MSG_APP_INFO: u8 = 0x04;

pub const BUTTON_SHIFT_UP: u8 = 0x01;
pub const BUTTON_SHIFT_DOWN: u8 = 0x02;
pub const BUTTON_GEAR_SET: u8 = 0x03;
pub const BUTTON_UP: u8 = 0x10;
pub const BUTTON_DOWN: u8 = 0x11;
pub const BUTTON_LEFT: u8 = 0x12;
pub const BUTTON_RIGHT: u8 = 0x13;
pub const BUTTON_SELECT: u8 = 0x14;
pub const BUTTON_BACK: u8 = 0x15;
pub const BUTTON_MENU: u8 = 0x16;
pub const BUTTON_STEER_LEFT: u8 = 0x18;
pub const BUTTON_STEER_RIGHT: u8 = 0x19;
pub const BUTTON_BRAKE: u8 = 0x1A;
pub const BUTTON_STEERING_ANGLE: u8 = 0x1B;

/// The actions consumed by default; sent to the device in the App Information message.
pub const SUPPORTED_BUTTONS: [u8; 14] = [
	BUTTON_SHIFT_UP,
	BUTTON_SHIFT_DOWN,
	BUTTON_GEAR_SET,
	BUTTON_STEER_LEFT,
	BUTTON_STEER_RIGHT,
	BUTTON_BRAKE,
	BUTTON_STEERING_ANGLE,
	BUTTON_UP,
	BUTTON_DOWN,
	BUTTON_LEFT,
	BUTTON_RIGHT,
	BUTTON_SELECT,
	BUTTON_BACK,
	BUTTON_MENU,
];

/// Version of the App Information layout written by [`encode_app_info`].
const APP_INFO_VERSION: u8 = 0x01;
/// Longest app id and version string the protocol allows, in UTF-8 bytes; longer ones are cut.
const APP_INFO_MAX_STRING_BYTES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonState {
	pub id: u8,
	pub state: u8,
}

/// Parses one complete button state message as one BLE notification delivers it: 0x01 followed by (id, state)
/// pairs. Anything else, and an odd trailing byte, is ignored.
pub fn parse_button_state(data: &[u8]) -> Vec<ButtonState> {
	match data {
		[MSG_BUTTON_STATE, rest @ ..] if !rest.is_empty() => rest
			.as_chunks::<2>()
			.0
			.iter()
			.map(|p| ButtonState { id: p[0], state: p[1] })
			.collect(),
		_ => Vec::new(),
	}
}

/// The App Information message telling the device which actions this app consumes.
pub fn encode_app_info(app_id: &str, app_version: &str, buttons: &[u8]) -> Vec<u8> {
	let cut = |s: &str| s.as_bytes()[..s.len().min(APP_INFO_MAX_STRING_BYTES)].to_vec();
	let (id, version) = (cut(app_id), cut(app_version));
	let mut out = vec![MSG_APP_INFO, APP_INFO_VERSION, id.len() as u8];
	out.extend(id);
	out.push(version.len() as u8);
	out.extend(version);
	out.push(buttons.len() as u8);
	out.extend(buttons);
	out
}

/// Splits the TCP byte stream into messages. The protocol has no length prefix, and messages often arrive glued
/// together in one read or split across two, so the bytes are segmented using the protocol's own constraints: a button
/// state message is 0x01 followed by (id, state) pairs, a device status message is 0x02, a battery level (0..100 or
/// 0xFF) and a connected flag (0 or 1), and the shift buttons (ids 0x01 and 0x02, the same values as those message
/// types) are digital and never carry a state above 1. Of the segmentations that use every byte, the one with the
/// fewest messages wins. Bytes at the end that do not yet complete a message wait for the next read; bytes that can
/// never become a message are dropped one at a time until the stream parses again.
#[derive(Debug, Default)]
pub struct StreamParser {
	pending: Vec<u8>,
	saw_status: bool,
}

/// The most bytes kept waiting for a message's remainder; a device never sends messages this long.
const MAX_PENDING: usize = 256;

impl StreamParser {
	/// Whether the device has sent a device status message, which devices are asked to repeat every 30 to 60 s.
	pub fn saw_status(&self) -> bool {
		self.saw_status
	}

	pub fn feed(&mut self, read: &[u8], sink: &mut dyn FnMut(ButtonState)) {
		let mut data = std::mem::take(&mut self.pending);
		data.extend_from_slice(read);
		for start in 0..data.len() {
			if let Some(end) = segment_end(&data, start) {
				self.emit(&data, start, end, sink);
				self.pending = data[end..].to_vec();
				return;
			}
		}
	}

	/// Emits the messages in `data[from..end]`, choosing the segmentation with the fewest messages.
	fn emit(&mut self, data: &[u8], from: usize, end: usize, sink: &mut dyn FnMut(ButtonState)) {
		let mut count = vec![usize::MAX; end + 1];
		let mut next = vec![0; end + 1];
		count[end] = 0;
		for p in (from..end).rev() {
			match data[p] {
				MSG_DEVICE_STATUS => {
					if p + 3 <= end && looks_like_status(data, p) && count[p + 3] != usize::MAX {
						count[p] = count[p + 3] + 1;
						next[p] = p + 3;
					}
				}
				MSG_BUTTON_STATE => {
					let mut q = p + 1;
					while q + 1 < end && pair_valid(data[q], data[q + 1]) {
						if count[q + 2] != usize::MAX && count[q + 2] < count[p] {
							count[p] = count[q + 2] + 1;
							next[p] = q + 2;
						}
						q += 2;
					}
				}
				_ => {}
			}
		}
		let mut p = from;
		while p < end {
			if data[p] == MSG_DEVICE_STATUS {
				self.saw_status = true;
			} else {
				for pair in data[p + 1..next[p]].as_chunks::<2>().0 {
					sink(ButtonState {
						id: pair[0],
						state: pair[1],
					});
				}
			}
			p = next[p];
		}
	}
}

/// The furthest position up to which `data` from `start` splits into whole messages while the bytes after it begin a
/// message still to come, or `None` when no such position exists.
fn segment_end(data: &[u8], start: usize) -> Option<usize> {
	let mut reach = vec![false; data.len() + 1];
	reach[start] = true;
	for p in start..data.len() {
		if !reach[p] {
			continue;
		}
		match data[p] {
			MSG_DEVICE_STATUS => {
				if p + 3 <= data.len() && looks_like_status(data, p) {
					reach[p + 3] = true;
				}
			}
			MSG_BUTTON_STATE => {
				let mut q = p + 1;
				while q + 1 < data.len() && pair_valid(data[q], data[q + 1]) {
					reach[q + 2] = true;
					q += 2;
				}
			}
			_ => {}
		}
	}
	(start..=data.len()).rev().find(|&end| reach[end] && incomplete_message(data, end))
}

/// Whether the bytes from `at` are empty or the beginning of a message whose rest has not arrived.
fn incomplete_message(data: &[u8], at: usize) -> bool {
	let remaining = data.len() - at;
	if remaining == 0 {
		return true;
	}
	if remaining > MAX_PENDING {
		return false;
	}
	match data[at] {
		MSG_DEVICE_STATUS => {
			let battery = if remaining > 1 { data[at + 1] } else { 0 };
			remaining < 3 && (battery <= 100 || battery == 0xFF)
		}
		MSG_BUTTON_STATE => data[at + 1..].as_chunks::<2>().0.iter().all(|p| pair_valid(p[0], p[1])),
		_ => false,
	}
}

/// The shift buttons share their ids with the message types and are digital, which tells the two apart.
fn pair_valid(id: u8, state: u8) -> bool {
	(id != BUTTON_SHIFT_UP && id != BUTTON_SHIFT_DOWN) || state <= 1
}

fn looks_like_status(data: &[u8], from: usize) -> bool {
	let (battery, connected) = (data[from + 1], data[from + 2]);
	(battery <= 100 || battery == 0xFF) && connected <= 1
}

/// Brake states 2..201 are 0..100 %; anything above that is out of range and counts as full.
const BRAKE_MAX_STATE: u8 = 0xC9;
/// Most queued presses kept between two polls.
const MAX_QUEUED_PRESSES: usize = 64;

/// What the controller's buttons add up to. Steering is -1 (left) to +1 (right), brake 0 to 1.
#[derive(Debug, Clone)]
pub struct Controls {
	last_state: [u8; 256],
	left: f64,
	right: f64,
	brake: f64,
	steering_angle: Option<f64>,
	/// Shift presses since the last [`Controls::take_shifts`]: positive is up.
	shifts: i32,
	/// An absolute gear the device asked for, or 0.
	gear_set: i32,
	/// Menu buttons (0x10..0x16) and custom actions (0x80..0x9F, 0x24, 0x40, 0x44), once per press, in order.
	presses: Vec<u8>,
}

impl Default for Controls {
	fn default() -> Self {
		Controls {
			last_state: [0; 256],
			left: 0.0,
			right: 0.0,
			brake: 0.0,
			steering_angle: None,
			shifts: 0,
			gear_set: 0,
			presses: Vec::new(),
		}
	}
}

impl Controls {
	pub fn apply(&mut self, button: ButtonState) {
		let ButtonState { id, state } = button;
		let previous = std::mem::replace(&mut self.last_state[id as usize], state);
		let pressed = previous == 0 && state != 0;
		match id {
			BUTTON_STEERING_ANGLE => {
				if state == 0 {
					self.steering_angle = None;
				} else if (2..=254).contains(&state) {
					self.steering_angle = Some((state as f64 - 128.0) * 0.5);
				}
			}
			BUTTON_STEER_LEFT => self.left = steer_magnitude(state),
			BUTTON_STEER_RIGHT => self.right = steer_magnitude(state),
			BUTTON_BRAKE => self.brake = brake_strength(state),
			BUTTON_SHIFT_UP if pressed => self.shifts += 1,
			BUTTON_SHIFT_DOWN if pressed => self.shifts -= 1,
			// 0 and 1 mean "no change"; 2.. is gear + 1.
			BUTTON_GEAR_SET if state >= 2 => self.gear_set = state as i32 - 1,
			BUTTON_UP..=BUTTON_MENU | 0x80..=0x9F | 0x24 | 0x40 | 0x44 if pressed && self.presses.len() < MAX_QUEUED_PRESSES => {
				self.presses.push(id)
			}
			_ => {}
		}
	}

	/// Called when the device goes away: nothing may stay pressed.
	pub fn release_all(&mut self) {
		*self = Controls::default();
	}

	/// -1 (left) to +1 (right). A calibrated angle wins over the digital buttons.
	pub fn steering(&self) -> f64 {
		match self.steering_angle {
			Some(angle) => angle / 63.0,
			None => (self.right - self.left).clamp(-1.0, 1.0),
		}
	}

	/// Calibrated handlebar angle in degrees, positive right; `None` asks the vehicle to use ordinary steering.
	pub fn steering_angle(&self) -> Option<f64> {
		self.steering_angle
	}

	pub fn brake(&self) -> f64 {
		self.brake
	}

	pub fn take_shifts(&mut self) -> i32 {
		std::mem::take(&mut self.shifts)
	}

	pub fn take_gear_set(&mut self) -> Option<i32> {
		Some(std::mem::take(&mut self.gear_set)).filter(|g| *g > 0)
	}

	pub fn take_presses(&mut self) -> Vec<u8> {
		std::mem::take(&mut self.presses)
	}
}

fn steer_magnitude(state: u8) -> f64 {
	match state {
		0 => 0.0,
		1 => 1.0,
		s => ((s as f64 - 1.0) / 254.0).min(1.0),
	}
}

fn brake_strength(state: u8) -> f64 {
	match state {
		0 => 0.0,
		1 => 1.0,
		s if s > BRAKE_MAX_STATE => 1.0,
		s => ((s as f64 - 1.0) / 100.0).min(1.0),
	}
}

/// Blends one tick of steering; a factor of one applies the target immediately.
pub fn smooth_steering(previous: f64, target: f64, factor: f64) -> f64 {
	let alpha = if factor.is_finite() { factor.clamp(0.05, 1.0) } else { 1.0 };
	previous + (target - previous) * alpha
}

/// Treats angles below the threshold as straight.
pub fn deadzone(angle: f64, degrees: f64) -> f64 {
	let threshold = if degrees.is_finite() { degrees.clamp(0.0, 30.0) } else { 5.0 };
	if angle.is_finite() && angle.abs() >= threshold {
		angle
	} else {
		0.0
	}
}

/// Scales steering without changing its direction, within the vehicle's supported range.
pub fn scaled_steering(value: f64, sensitivity: f64, limit: f64) -> f64 {
	let multiplier = if sensitivity.is_finite() {
		sensitivity.clamp(0.1, 3.0)
	} else {
		1.0
	};
	if value.is_finite() {
		(value * multiplier).clamp(-limit, limit)
	} else {
		0.0
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn pair(id: u8, state: u8) -> ButtonState {
		ButtonState { id, state }
	}

	fn parse(reads: &[&[u8]]) -> Vec<ButtonState> {
		let mut parser = StreamParser::default();
		let mut seen = Vec::new();
		for read in reads {
			parser.feed(read, &mut |b| seen.push(b));
		}
		seen
	}

	#[test]
	fn glued_and_split_messages() {
		assert_eq!(parse(&[&[1, 1, 1]]), [pair(1, 1)]);
		assert_eq!(parse(&[&[1, 1, 0, 1, 0x1B, 0x86]]), [pair(1, 0), pair(0x1B, 0x86)]);
		let three = parse(&[&[1, 1, 1, 1, 0x1B, 0x86, 1, 0x1B, 0x87]]);
		assert_eq!(three, [pair(1, 1), pair(0x1B, 0x86), pair(0x1B, 0x87)]);
		assert!(three.iter().all(|b| b.id < 0x80), "no custom action from glued steering bytes");
		assert_eq!(parse(&[&[1, 1, 1, 1, 1, 0]]), [pair(1, 1), pair(1, 0)]);
		assert_eq!(parse(&[&[1, 1, 1, 2, 0]]), [pair(1, 1), pair(2, 0)]);
		assert_eq!(parse(&[&[1, 0x10, 1, 2, 0x64, 1]]), [pair(0x10, 1)]);
	}

	#[test]
	fn status_split_and_resync() {
		let mut parser = StreamParser::default();
		let mut seen = Vec::new();
		parser.feed(&[1, 0x18, 1, 2, 0x55, 1, 1, 0x18, 0], &mut |b| seen.push(b));
		assert_eq!(seen, [pair(0x18, 1), pair(0x18, 0)]);
		assert!(parser.saw_status());

		let mut parser = StreamParser::default();
		let mut seen = Vec::new();
		parser.feed(&[1, 0x1B], &mut |b| seen.push(b));
		assert!(seen.is_empty(), "half a message waits");
		parser.feed(&[0x94, 1, 0x1A, 1], &mut |b| seen.push(b));
		assert_eq!(seen, [pair(0x1B, 0x94), pair(0x1A, 1)]);
		parser.feed(&[2], &mut |b| seen.push(b));
		assert!(!parser.saw_status());
		parser.feed(&[0xFF, 1], &mut |b| seen.push(b));
		assert!(parser.saw_status());

		assert_eq!(parse(&[&[7, 9, 1, 0x10, 1]]), [pair(0x10, 1)]);
		let mut endless = vec![0x1B; 300];
		endless[0] = 1;
		assert!(
			parse(&[&endless, &[1, 0x10, 1]]).contains(&pair(0x10, 1)),
			"recovers from an overlong pending message"
		);
		assert_eq!(parse_button_state(&[1, 0x11, 1, 0x14, 1]), [pair(0x11, 1), pair(0x14, 1)]);
	}

	#[test]
	fn app_info() {
		assert_eq!(
			encode_app_info("App", "1.0", &[1, 2]),
			[4, 1, 3, b'A', b'p', b'p', 3, b'1', b'.', b'0', 2, 1, 2]
		);
		assert_eq!(encode_app_info(&"x".repeat(40), "", &[])[2], 32);
	}

	#[test]
	fn controls() {
		let mut c = Controls::default();
		c.apply(pair(BUTTON_STEER_LEFT, 1));
		c.apply(pair(BUTTON_STEERING_ANGLE, 148));
		assert_eq!(c.steering_angle(), Some(10.0));
		assert!(c.steering() > 0.0, "a calibrated angle overrides digital left");
		c.apply(pair(BUTTON_STEERING_ANGLE, 108));
		assert_eq!(c.steering_angle(), Some(-10.0));
		c.apply(pair(BUTTON_STEERING_ANGLE, 255));
		assert_eq!(c.steering_angle(), Some(-10.0), "reserved values do not alter the angle");
		c.apply(pair(BUTTON_STEERING_ANGLE, 128));
		assert_eq!((c.steering_angle(), c.steering()), (Some(0.0), 0.0));
		c.apply(pair(BUTTON_STEERING_ANGLE, 0));
		assert_eq!((c.steering_angle(), c.steering()), (None, -1.0));
		c.apply(pair(BUTTON_SHIFT_UP, 1));
		c.apply(pair(BUTTON_SHIFT_UP, 1));
		c.apply(pair(BUTTON_SHIFT_UP, 0));
		c.apply(pair(BUTTON_SHIFT_DOWN, 1));
		c.apply(pair(BUTTON_SHIFT_DOWN, 0));
		c.apply(pair(BUTTON_SHIFT_DOWN, 1));
		assert_eq!(c.take_shifts(), -1, "one step per press");
		c.apply(pair(BUTTON_GEAR_SET, 1));
		assert_eq!(c.take_gear_set(), None);
		c.apply(pair(BUTTON_GEAR_SET, 5));
		assert_eq!((c.take_gear_set(), c.take_gear_set()), (Some(4), None));
		c.apply(pair(BUTTON_BRAKE, 51));
		assert_eq!(c.brake(), 0.5);
		c.apply(pair(BUTTON_BRAKE, 250));
		assert_eq!(c.brake(), 1.0);
		c.apply(pair(BUTTON_MENU, 1));
		c.apply(pair(BUTTON_MENU, 1));
		c.apply(pair(0x85, 1));
		c.apply(pair(0x30, 1));
		assert_eq!(c.take_presses(), [BUTTON_MENU, 0x85]);
		c.release_all();
		assert_eq!((c.steering_angle(), c.steering(), c.brake()), (None, 0.0, 0.0));
	}

	#[test]
	fn steering_helpers() {
		assert_eq!(scaled_steering(20.0, 0.5, 63.0), 10.0);
		assert_eq!(scaled_steering(-20.0, 2.0, 63.0), -40.0);
		assert_eq!(scaled_steering(40.0, 3.0, 63.0), 63.0);
		assert_eq!(scaled_steering(0.8, 2.0, 1.0), 1.0);
		assert_eq!(scaled_steering(20.0, f64::NAN, 63.0), 20.0);
		assert_eq!(deadzone(4.0, 5.0), 0.0);
		assert_eq!(deadzone(-6.0, 5.0), -6.0);
		assert_eq!(smooth_steering(0.0, 1.0, 0.5), 0.5);
	}
}
