//! The C ABI of velocore, declared in `include/velocore.h`.
//!
//! Every function returns at once and may be called from any thread, though games normally call them from their main
//! thread once per frame. Structured data that varies in size (events, device lists, devices to connect to) crosses as
//! UTF-8 JSON; the per-frame readings cross as the fixed `VcSnapshot` struct. Panics never unwind into the caller.

use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::time::Duration;

use velocore::{Backend, ControlMode, DeviceRef, Engine, GearConfig, Ride, Role, Settings, Snapshot};

/// Bumped on every incompatible change of this interface.
pub const VC_ABI_VERSION: u32 = 3;
/// `vc_create` flag: talk to simulated devices instead of the platform's Bluetooth stack.
pub const VC_SIMULATED: u32 = 1;

pub struct VcEngine {
	engine: Engine,
	/// An event that did not fit the caller's buffer, kept for the next call.
	pending: Mutex<Option<String>>,
}

#[repr(C)]
pub struct VcSettings {
	pub resistance_enabled: u8,
	pub virtual_shifting: u8,
	pub auto_reconnect: u8,
	/// 0 SIM, 1 dynamic virtual-gearing ERG.
	pub control_mode: u8,
	pub intensity: f64,
	pub grade_smoothing_s: f64,
	pub wheel_circumference_m: f64,
}

#[repr(C)]
pub struct VcRide {
	pub gradient: f64,
	pub rolling_resistance: f64,
	pub slope_scale: f64,
	pub mass_kg: f64,
	pub drag_area_m2: f64,
}

fn guard<T>(fallback: T, body: impl FnOnce() -> T) -> T {
	catch_unwind(AssertUnwindSafe(body)).unwrap_or(fallback)
}

/// # Safety
/// `engine` must be null or a pointer returned by `vc_create` and not yet destroyed.
unsafe fn engine<'a>(engine: *const VcEngine) -> Option<&'a VcEngine> {
	// SAFETY: guaranteed by the caller.
	unsafe { engine.as_ref() }
}

/// # Safety
/// `text` must be null or a NUL-terminated string valid for the duration of the call.
unsafe fn text(text: *const c_char) -> Option<String> {
	if text.is_null() {
		return None;
	}
	// SAFETY: guaranteed by the caller.
	unsafe { CStr::from_ptr(text) }.to_str().ok().map(str::to_owned)
}

/// Copies `text` and a NUL into `buf` if it fits. Returns the size it needs, NUL included.
///
/// # Safety
/// `buf` must be null or point to `cap` writable bytes.
unsafe fn copy_out(text: &str, buf: *mut c_char, cap: usize) -> usize {
	let needed = text.len() + 1;
	if !buf.is_null() && needed <= cap {
		// SAFETY: guaranteed by the caller; `needed <= cap`.
		unsafe {
			std::ptr::copy_nonoverlapping(text.as_ptr(), buf.cast(), text.len());
			*buf.add(text.len()) = 0;
		}
	}
	needed
}

fn role(value: u8) -> Option<Role> {
	Role::from_u8(value)
}

#[unsafe(no_mangle)]
pub extern "C" fn vc_abi_version() -> u32 {
	VC_ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn vc_snapshot_size() -> usize {
	size_of::<Snapshot>()
}

/// Starts an engine. Returns null if its threads could not start.
#[unsafe(no_mangle)]
pub extern "C" fn vc_create(flags: u32) -> *mut VcEngine {
	guard(std::ptr::null_mut(), || {
		let backend = if flags & VC_SIMULATED != 0 {
			Backend::Simulated
		} else {
			Backend::Bluetooth
		};
		match Engine::new(backend) {
			Ok(engine) => Box::into_raw(Box::new(VcEngine {
				engine,
				pending: Mutex::new(None),
			})),
			Err(_) => std::ptr::null_mut(),
		}
	})
}

/// Puts the trainer on a flat road, closes every link and frees the engine. Blocks for a few seconds at most.
///
/// # Safety
/// `engine` must be null or a pointer returned by `vc_create`; it is invalid afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_destroy(engine: *mut VcEngine) {
	if !engine.is_null() {
		// SAFETY: guaranteed by the caller.
		guard((), || drop(unsafe { Box::from_raw(engine) }));
	}
}

/// # Safety
/// `engine` must be valid or null; `out` must be null or point to a `VcSnapshot`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_snapshot(engine: *const VcEngine, out: *mut Snapshot) {
	// SAFETY: guaranteed by the caller.
	if let (Some(e), Some(out)) = (unsafe { self::engine(engine) }, unsafe { out.as_mut() }) {
		*out = guard(Snapshot::default(), || e.engine.snapshot());
	}
}

/// Takes the next event as JSON. Returns 0 when there is none, otherwise the size it needs, NUL included. When that
/// is more than `cap` nothing is written and the event waits for a call with a bigger buffer.
///
/// # Safety
/// `engine` must be valid or null; `buf` must be null or point to `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_next_event(engine: *const VcEngine, buf: *mut c_char, cap: usize) -> usize {
	// SAFETY: guaranteed by the caller.
	let Some(e) = (unsafe { self::engine(engine) }) else { return 0 };
	guard(0, || {
		let mut pending = e.pending.lock().unwrap();
		if pending.is_none() {
			*pending = e.engine.poll_event().and_then(|event| serde_json::to_string(&event).ok());
		}
		let Some(json) = pending.as_deref() else { return 0 };
		// SAFETY: guaranteed by the caller.
		let needed = unsafe { copy_out(json, buf, cap) };
		if needed <= cap {
			*pending = None;
		}
		needed
	})
}

/// Writes the devices found so far as a JSON array. Returns the size it needs, NUL included; nothing is written when
/// that is more than `cap`.
///
/// # Safety
/// `engine` must be valid or null; `buf` must be null or point to `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_devices(engine: *const VcEngine, buf: *mut c_char, cap: usize) -> usize {
	// SAFETY: guaranteed by the caller.
	let Some(e) = (unsafe { self::engine(engine) }) else { return 0 };
	let json = guard(String::from("[]"), || {
		serde_json::to_string(&e.engine.devices()).unwrap_or_else(|_| "[]".into())
	});
	// SAFETY: guaranteed by the caller.
	unsafe { copy_out(&json, buf, cap) }
}

/// Writes the trainer control state as a JSON object, or `null` without a trainer. Sizes work as for `vc_devices`.
///
/// # Safety
/// `engine` must be valid or null; `buf` must be null or point to `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_diagnostics(engine: *const VcEngine, buf: *mut c_char, cap: usize) -> usize {
	// SAFETY: guaranteed by the caller.
	let Some(e) = (unsafe { self::engine(engine) }) else { return 0 };
	let json = guard(String::from("null"), || {
		serde_json::to_string(&e.engine.diagnostics()).unwrap_or_else(|_| "null".into())
	});
	// SAFETY: guaranteed by the caller.
	unsafe { copy_out(&json, buf, cap) }
}

fn device(json: Option<String>) -> Option<DeviceRef> {
	serde_json::from_str(&json?).ok()
}

/// Connects a role to a device given as JSON, as `vc_devices` lists it. Returns 0, or -1 for a bad role or device.
///
/// # Safety
/// `engine` must be valid or null; `device_json` must be null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_connect(engine: *const VcEngine, role: u8, device_json: *const c_char) -> i32 {
	// SAFETY: guaranteed by the caller.
	let (Some(e), Some(role), Some(device)) = (
		unsafe { self::engine(engine) },
		self::role(role),
		device(unsafe { text(device_json) }),
	) else {
		return -1;
	};
	e.engine.connect(role, device);
	0
}

/// Sets the device a role reconnects to in the background, or forgets it when `device_json` is null.
/// Returns 0, or -1 for a bad role or device.
///
/// # Safety
/// `engine` must be valid or null; `device_json` must be null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_remember(engine: *const VcEngine, role: u8, device_json: *const c_char) -> i32 {
	// SAFETY: guaranteed by the caller.
	let (Some(e), Some(role)) = (unsafe { self::engine(engine) }, self::role(role)) else {
		return -1;
	};
	// SAFETY: guaranteed by the caller.
	let json = unsafe { text(device_json) };
	let parsed = device(json.clone());
	if json.is_some() && parsed.is_none() {
		return -1;
	}
	e.engine.remember(role, parsed);
	0
}

/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_disconnect(engine: *const VcEngine, role: u8) {
	// SAFETY: guaranteed by the caller.
	if let (Some(e), Some(role)) = (unsafe { self::engine(engine) }, self::role(role)) {
		e.engine.disconnect(role);
	}
}

/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_scan(engine: *const VcEngine, duration_ms: u32) {
	// SAFETY: guaranteed by the caller.
	if let Some(e) = unsafe { self::engine(engine) } {
		e.engine.scan(Duration::from_millis(duration_ms.into()));
	}
}

/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_stop_scan(engine: *const VcEngine) {
	// SAFETY: guaranteed by the caller.
	if let Some(e) = unsafe { self::engine(engine) } {
		e.engine.stop_scan();
	}
}

/// # Safety
/// `engine` must be valid or null; `settings` must be null or point to a `VcSettings`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_settings(engine: *const VcEngine, settings: *const VcSettings) {
	// SAFETY: guaranteed by the caller.
	if let (Some(e), Some(s)) = (unsafe { self::engine(engine) }, unsafe { settings.as_ref() }) {
		e.engine.set_settings(Settings {
			resistance_enabled: s.resistance_enabled != 0,
			intensity: s.intensity,
			grade_smoothing_s: s.grade_smoothing_s,
			virtual_shifting: s.virtual_shifting != 0,
			wheel_circumference_m: s.wheel_circumference_m,
			control_mode: if s.control_mode == 1 { ControlMode::Erg } else { ControlMode::Sim },
			auto_reconnect: s.auto_reconnect != 0,
		});
	}
}

/// Validates and copies {"ratios":[1,2,3],"starting_gear":2}. Returns -1 on invalid input; current gears survive.
///
/// # Safety
/// `engine` must be valid or null; `json` must be null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_gears(engine: *const VcEngine, json: *const c_char) -> i32 {
	let (Some(e), Some(json)) = (unsafe { self::engine(engine) }, unsafe { text(json) }) else {
		return -1;
	};
	let Ok(config) = serde_json::from_str::<GearConfig>(&json) else {
		return -1;
	};
	e.engine.set_gears(config);
	0
}

/// Sets exclusive workout ownership; NaN clears it. Returns -1 for an invalid target.
///
/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_workout_power(engine: *const VcEngine, watts: f64) -> i32 {
	let Some(e) = (unsafe { self::engine(engine) }) else {
		return -1;
	};
	e.engine
		.set_workout_power(if watts.is_nan() { None } else { Some(watts) })
		.map_or(-1, |_| 0)
}

/// What the ridden vehicle feels this frame; null when nothing is ridden, which returns the trainer to a flat road.
///
/// # Safety
/// `engine` must be valid or null; `ride` must be null or point to a `VcRide`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_ride(engine: *const VcEngine, ride: *const VcRide) {
	// SAFETY: guaranteed by the caller.
	if let Some(e) = unsafe { self::engine(engine) } {
		// SAFETY: guaranteed by the caller.
		let ride = unsafe { ride.as_ref() }.map(|r| Ride {
			gradient: r.gradient,
			rolling_resistance: r.rolling_resistance,
			slope_scale: r.slope_scale,
			mass_kg: r.mass_kg,
			drag_area_m2: r.drag_area_m2,
		});
		e.engine.set_ride(ride);
	}
}

/// A ratio from the game's own drivetrain instead of the virtual gear; 0 or NaN goes back to the virtual gear.
///
/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_external_ratio(engine: *const VcEngine, ratio: f64) {
	// SAFETY: guaranteed by the caller.
	if let Some(e) = unsafe { self::engine(engine) } {
		e.engine.set_external_ratio(Some(ratio).filter(|r| r.is_finite() && *r > 0.0));
	}
}

/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_shift(engine: *const VcEngine, delta: i32) {
	// SAFETY: guaranteed by the caller.
	if let Some(e) = unsafe { self::engine(engine) } {
		e.engine.shift(delta);
	}
}

/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_gear(engine: *const VcEngine, gear: i32) {
	// SAFETY: guaranteed by the caller.
	if let Some(e) = unsafe { self::engine(engine) } {
		e.engine.set_gear(gear);
	}
}

/// # Safety
/// `engine` must be valid or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_network_discovery(engine: *const VcEngine, on: u8) {
	// SAFETY: guaranteed by the caller.
	if let Some(e) = unsafe { self::engine(engine) } {
		e.engine.set_network_discovery(on != 0);
	}
}

/// The app name and version controllers are told about. Returns 0, or -1 for missing strings.
///
/// # Safety
/// `engine` must be valid or null; `id` and `version` must be null or NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_app(engine: *const VcEngine, id: *const c_char, version: *const c_char) -> i32 {
	// SAFETY: guaranteed by the caller.
	let (Some(e), Some(id), Some(version)) = (unsafe { self::engine(engine) }, unsafe { text(id) }, unsafe { text(version) }) else {
		return -1;
	};
	e.engine.set_app(&id, &version);
	0
}

#[cfg(test)]
mod tests {
	use std::ffi::CString;
	use std::mem::offset_of;

	use super::*;

	#[test]
	fn snapshot_layout_matches_the_header() {
		assert_eq!(size_of::<VcSettings>(), 32);
		assert_eq!(offset_of!(VcSettings, control_mode), 3);
		assert_eq!(offset_of!(VcSettings, intensity), 8);
		assert_eq!(offset_of!(VcSettings, wheel_circumference_m), 24);
		assert_eq!(size_of::<Snapshot>(), 128);
		assert_eq!(offset_of!(Snapshot, roles), 4);
		assert_eq!(offset_of!(Snapshot, power_watts), 40);
		assert_eq!(offset_of!(Snapshot, gear), 72);
		assert_eq!(offset_of!(Snapshot, gear_ratio), 80);
		assert_eq!(offset_of!(Snapshot, acknowledged_grade_percent), 120);
	}

	#[test]
	fn simulated_engine_round_trip() {
		unsafe {
			let e = vc_create(VC_SIMULATED);
			assert!(!e.is_null());
			let trainer = CString::new(r#"{"transport":"bluetooth","id":"trainer"}"#).unwrap();
			assert_eq!(vc_connect(e, 0, trainer.as_ptr()), 0);
			assert_eq!(vc_connect(e, 9, trainer.as_ptr()), -1);
			let bad = CString::new("{").unwrap();
			assert_eq!(vc_connect(e, 0, bad.as_ptr()), -1);
			let mut snapshot = Snapshot::default();
			for _ in 0..100 {
				std::thread::sleep(Duration::from_millis(20));
				vc_snapshot(e, &mut snapshot);
				if snapshot.cadence_rpm == 90.0 {
					break;
				}
			}
			assert_eq!(snapshot.roles[0].state, 2);
			assert_eq!(snapshot.cadence_rpm, 90.0);
			let needed = vc_next_event(e, std::ptr::null_mut(), 0);
			assert!(needed > 1, "an event waits for a buffer that fits");
			let mut buf = vec![0 as c_char; needed];
			assert_eq!(vc_next_event(e, buf.as_mut_ptr(), buf.len()), needed);
			let json = CStr::from_ptr(buf.as_ptr()).to_str().unwrap();
			assert!(json.starts_with('{') && json.contains("\"type\""), "{json}");
			vc_destroy(e);
		}
	}
}
