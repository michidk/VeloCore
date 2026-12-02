//! Native ABI 4. See `include/velocore.h` and `docs/c-api.md` for ownership, threading and version negotiation.
//! All pointers must be aligned, valid for the documented extent and non-overlapping with other arguments.
//! Engine handles must originate here. Destruction requires exclusive access; no function accepts stale handles.

mod types;
pub use types::*;

use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::time::Duration;
use velocore::{Backend, ControlMode, DeviceRef, Engine, GearConfig, Ride, Role, Settings, limits};

type Result<T> = std::result::Result<T, VcStatus>;

pub struct VcEngine {
	engine: Engine,
	pending: Mutex<Option<String>>,
}

fn boundary(body: impl FnOnce() -> Result<()>) -> VcStatus {
	catch_unwind(AssertUnwindSafe(body))
		.unwrap_or(Err(VC_INTERNAL_ERROR))
		.map_or_else(|s| s, |()| VC_OK)
}

unsafe fn header<T>(p: *const T) -> Result<VcHeader> {
	if p.is_null() {
		return Err(VC_INVALID_ARGUMENT);
	}
	// Read only the baseline header until the caller's allocation extent has been checked.
	let h = unsafe { p.cast::<VcHeader>().read() };
	if h.abi_version != VC_ABI_VERSION || (h.struct_size as usize) < size_of::<T>() {
		return Err(VC_INCOMPATIBLE_ABI);
	}
	Ok(h)
}
unsafe fn input<T: Copy>(p: *const T) -> Result<T> {
	unsafe {
		header(p)?;
		Ok(p.read())
	}
}
unsafe fn init<T>(out: *mut T, size: u32, value: T) -> Result<()> {
	if out.is_null() {
		return Err(VC_INVALID_ARGUMENT);
	}
	if (size as usize) < size_of::<T>() {
		return Err(VC_INCOMPATIBLE_ABI);
	}
	unsafe {
		out.write(value);
		(*out.cast::<VcHeader>()).struct_size = size;
	}
	Ok(())
}
unsafe fn active<'a>(p: *const VcEngine) -> Result<&'a VcEngine> {
	let e = unsafe { p.as_ref() }.ok_or(VC_INVALID_ARGUMENT)?;
	if e.engine.is_closed() {
		return Err(VC_CLOSED);
	}
	Ok(e)
}
unsafe fn text<'a>(p: *const c_char) -> Result<&'a str> {
	if p.is_null() {
		return Err(VC_INVALID_ARGUMENT);
	}
	unsafe { CStr::from_ptr(p) }.to_str().map_err(|_| VC_INVALID_ARGUMENT)
}
fn role(value: u8) -> Result<Role> {
	Role::from_u8(value).ok_or(VC_INVALID_ARGUMENT)
}
fn finite(value: f64, min: f64, max: f64) -> bool {
	value.is_finite() && (min..=max).contains(&value)
}
fn device(json: &str) -> Result<DeviceRef> {
	let d: DeviceRef = serde_json::from_str(json).map_err(|_| VC_INVALID_ARGUMENT)?;
	match &d {
		DeviceRef::Bluetooth { id, .. } if id.is_empty() => return Err(VC_INVALID_ARGUMENT),
		DeviceRef::Network { key, host, port, .. } => {
			if !cfg!(feature = "network") {
				return Err(VC_UNSUPPORTED);
			}
			if key.is_empty() || (!key.starts_with("net:") && (host.is_empty() || *port == 0)) {
				return Err(VC_INVALID_ARGUMENT);
			}
		}
		_ => {}
	}
	Ok(d)
}
fn submitted(e: &VcEngine) -> Result<()> {
	if e.engine.is_closed() { Err(VC_CLOSED) } else { Ok(()) }
}
unsafe fn buffer(buf: *mut c_char, cap: usize, required: *mut usize) -> Result<()> {
	if required.is_null() || (buf.is_null() && cap != 0) {
		return Err(VC_INVALID_ARGUMENT);
	}
	unsafe { required.write(0) };
	Ok(())
}
unsafe fn copy_out(text: &str, buf: *mut c_char, cap: usize, required: *mut usize) -> Result<()> {
	let needed = text.len().checked_add(1).ok_or(VC_INTERNAL_ERROR)?;
	unsafe { required.write(needed) };
	if buf.is_null() || cap < needed {
		return Err(VC_BUFFER_TOO_SMALL);
	}
	unsafe {
		std::ptr::copy_nonoverlapping(text.as_ptr(), buf.cast(), text.len());
		buf.add(text.len()).write(0);
	}
	Ok(())
}

#[unsafe(no_mangle)]
pub extern "C" fn vc_abi_version() -> u32 {
	VC_ABI_VERSION
}
#[unsafe(no_mangle)]
pub extern "C" fn vc_json_version() -> u32 {
	VC_JSON_VERSION
}
#[unsafe(no_mangle)]
pub extern "C" fn vc_snapshot_size() -> usize {
	size_of::<VcSnapshot>()
}
#[unsafe(no_mangle)]
pub extern "C" fn vc_features() -> u32 {
	VC_FEATURE_SIMULATED
		| if cfg!(feature = "ble") { VC_FEATURE_BLE } else { 0 }
		| if cfg!(feature = "network") { VC_FEATURE_NETWORK } else { 0 }
}
/// Returns immutable library-owned UTF-8. Never free this pointer; unknown codes return "Unknown status".
#[unsafe(no_mangle)]
pub extern "C" fn vc_status_message(status: VcStatus) -> *const c_char {
	match status {
		VC_OK => c"Success",
		VC_NO_EVENT => c"No event",
		VC_BUFFER_TOO_SMALL => c"Buffer too small",
		VC_INVALID_ARGUMENT => c"Invalid argument",
		VC_INCOMPATIBLE_ABI => c"Incompatible ABI or structure size",
		VC_CLOSED => c"Engine closed",
		VC_INTERNAL_ERROR => c"Internal failure",
		VC_UNSUPPORTED => c"Unsupported build feature",
		_ => c"Unknown status",
	}
	.as_ptr()
}

/// Fill options defaults and version header. Reserved fields become zero. The output may be uninitialized.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_options_init(out: *mut VcEngineOptions, size: u32) -> VcStatus {
	boundary(|| unsafe { init(out, size, VcEngineOptions::default()) })
}
/// Fill settings defaults and version header. Reserved fields become zero. The output may be uninitialized.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_settings_init(out: *mut VcSettings, size: u32) -> VcStatus {
	boundary(|| unsafe { init(out, size, VcSettings::default()) })
}
/// Fill ride defaults and version header. Reserved fields become zero. The output may be uninitialized.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_ride_init(out: *mut VcRide, size: u32) -> VcStatus {
	boundary(|| unsafe { init(out, size, VcRide::default()) })
}
/// Initialize snapshot and version header. Reserved fields become zero. The output may be uninitialized.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_snapshot_init(out: *mut VcSnapshot, size: u32) -> VcStatus {
	boundary(|| unsafe { init(out, size, VcSnapshot::default()) })
}

/// Create an engine. The output owner must start NULL; failure leaves it unchanged.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_create(options: *const VcEngineOptions, out: *mut *mut VcEngine) -> VcStatus {
	boundary(|| {
		if out.is_null() || !unsafe { out.read() }.is_null() {
			return Err(VC_INVALID_ARGUMENT);
		}
		let options = unsafe { input(options)? };
		if options.flags & !VC_SIMULATED != 0 || options.reserved != 0 {
			return Err(VC_INVALID_ARGUMENT);
		}
		let backend = if options.flags & VC_SIMULATED != 0 {
			Backend::Simulated
		} else {
			Backend::Bluetooth
		};
		let engine = Engine::new(backend).map_err(|_| VC_INTERNAL_ERROR)?;
		unsafe {
			out.write(Box::into_raw(Box::new(VcEngine {
				engine,
				pending: Mutex::new(None),
			})))
		};
		Ok(())
	})
}
/// Clear the owner before freeing. A NULL owned handle succeeds; owner itself must be non-NULL.
/// Requires exclusive access and may wait approximately six seconds for hardware cleanup.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_destroy(owner: *mut *mut VcEngine) -> VcStatus {
	boundary(|| {
		if owner.is_null() {
			return Err(VC_INVALID_ARGUMENT);
		}
		let p = unsafe { owner.replace(std::ptr::null_mut()) };
		if !p.is_null() {
			drop(unsafe { Box::from_raw(p) });
		}
		Ok(())
	})
}
/// Copy telemetry. Initialize the output header before first use. Errors leave the snapshot untouched.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_snapshot(engine: *const VcEngine, out: *mut VcSnapshot) -> VcStatus {
	boundary(|| {
		let h = unsafe { header(out)? };
		let e = unsafe { active(engine)? };
		let mut s = VcSnapshot::from(e.engine.snapshot());
		s.struct_size = h.struct_size;
		s.abi_version = h.abi_version;
		unsafe { out.write(s) };
		Ok(())
	})
}
/// Read the next JSON event. Required includes the terminal NUL and must be non-NULL.
/// NULL buf with cap=0 queries without consuming. NULL with nonzero cap is invalid.
/// Short buffers stay untouched. An empty queue returns NO_EVENT and required=0.
/// Only a successful copy consumes the event. Retry BUFFER_TOO_SMALL if data grows.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_next_event(engine: *const VcEngine, buf: *mut c_char, cap: usize, required: *mut usize) -> VcStatus {
	boundary(|| {
		unsafe { buffer(buf, cap, required)? };
		let e = unsafe { active(engine)? };
		let mut pending = e.pending.lock().map_err(|_| VC_INTERNAL_ERROR)?;
		if pending.is_none() {
			*pending = e
				.engine
				.poll_event()
				.map(|event| serde_json::to_string(&event))
				.transpose()
				.map_err(|_| VC_INTERNAL_ERROR)?;
		}
		let Some(json) = pending.as_deref() else {
			return Err(VC_NO_EVENT);
		};
		unsafe { copy_out(json, buf, cap, required)? };
		*pending = None;
		Ok(())
	})
}
/// Read device JSON. Required includes the terminal NUL and must be non-NULL.
/// NULL buf with cap=0 queries size. Short buffers stay untouched; retry BUFFER_TOO_SMALL.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_devices(engine: *const VcEngine, buf: *mut c_char, cap: usize, required: *mut usize) -> VcStatus {
	boundary(|| {
		unsafe { buffer(buf, cap, required)? };
		let e = unsafe { active(engine)? };
		let json = serde_json::to_string(&e.engine.devices()).map_err(|_| VC_INTERNAL_ERROR)?;
		unsafe { copy_out(&json, buf, cap, required) }
	})
}
/// Read diagnostics JSON. Required includes the terminal NUL and must be non-NULL.
/// NULL buf with cap=0 queries size. Short buffers stay untouched; retry BUFFER_TOO_SMALL.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_diagnostics(engine: *const VcEngine, buf: *mut c_char, cap: usize, required: *mut usize) -> VcStatus {
	boundary(|| {
		unsafe { buffer(buf, cap, required)? };
		let e = unsafe { active(engine)? };
		let json = serde_json::to_string(&e.engine.diagnostics()).map_err(|_| VC_INTERNAL_ERROR)?;
		unsafe { copy_out(&json, buf, cap, required) }
	})
}
/// Connect using a JSON device identity returned by discovery or previously saved by the host.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_connect(engine: *const VcEngine, role_id: u8, json: *const c_char) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let r = role(role_id)?;
		let d = device(unsafe { text(json)? })?;
		e.engine.connect(r, d);
		submitted(e)
	})
}
/// Connect a Bluetooth device by nonempty id and role.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_connect_bluetooth(engine: *const VcEngine, role_id: u8, id: *const c_char) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let r = role(role_id)?;
		let id = unsafe { text(id)? };
		if id.is_empty() {
			return Err(VC_INVALID_ARGUMENT);
		}
		e.engine.connect(
			r,
			DeviceRef::Bluetooth {
				id: id.into(),
				name: String::new(),
			},
		);
		submitted(e)
	})
}
/// Connect OpenBikeControl TCP as the controller role. Host must be nonempty and port nonzero.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_connect_tcp(engine: *const VcEngine, host: *const c_char, port: u16) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let host = unsafe { text(host)? };
		if host.is_empty() || port == 0 {
			return Err(VC_INVALID_ARGUMENT);
		}
		if !cfg!(feature = "network") {
			return Err(VC_UNSUPPORTED);
		}
		e.engine.connect(
			Role::Controller,
			DeviceRef::Network {
				key: format!("tcp:{host}:{port}"),
				name: String::new(),
				host: host.into(),
				port,
			},
		);
		submitted(e)
	})
}
/// Remember a JSON device identity. NULL explicitly forgets; malformed input never forgets.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_remember(engine: *const VcEngine, role_id: u8, json: *const c_char) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let r = role(role_id)?;
		let d = if json.is_null() {
			None
		} else {
			Some(device(unsafe { text(json)? })?)
		};
		e.engine.remember(r, d);
		submitted(e)
	})
}
/// Disconnect the selected role.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_disconnect(engine: *const VcEngine, role_id: u8) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		e.engine.disconnect(role(role_id)?);
		submitted(e)
	})
}
/// Scan for devices for a nonzero duration in milliseconds.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_scan(engine: *const VcEngine, duration_ms: u32) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		if duration_ms == 0 {
			return Err(VC_INVALID_ARGUMENT);
		}
		e.engine.scan(Duration::from_millis(duration_ms.into()));
		submitted(e)
	})
}
/// Stop scanning for devices.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_stop_scan(engine: *const VcEngine) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		e.engine.stop_scan();
		submitted(e)
	})
}
/// Apply validated settings. Unsupported control modes are reported through diagnostics.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_settings(engine: *const VcEngine, settings: *const VcSettings) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let s = unsafe { input(settings)? };
		if s.resistance_enabled > 1
			|| s.virtual_shifting > 1
			|| s.auto_reconnect > 1
			|| s.control_mode > 1
			|| s.reserved != 0
			|| !finite(s.intensity, limits::MIN_INTENSITY, limits::MAX_INTENSITY)
			|| !finite(s.grade_smoothing_s, limits::MIN_GRADE_SMOOTHING_S, limits::MAX_GRADE_SMOOTHING_S)
			|| !finite(
				s.wheel_circumference_m,
				limits::MIN_WHEEL_CIRCUMFERENCE_M,
				limits::MAX_WHEEL_CIRCUMFERENCE_M,
			) {
			return Err(VC_INVALID_ARGUMENT);
		}
		e.engine.set_settings(Settings {
			resistance_enabled: s.resistance_enabled != 0,
			virtual_shifting: s.virtual_shifting != 0,
			auto_reconnect: s.auto_reconnect != 0,
			control_mode: if s.control_mode == 0 { ControlMode::Sim } else { ControlMode::Erg },
			intensity: s.intensity,
			grade_smoothing_s: s.grade_smoothing_s,
			wheel_circumference_m: s.wheel_circumference_m,
		});
		submitted(e)
	})
}
/// Copy a validated ordered gear configuration before returning.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_gears(engine: *const VcEngine, config: *const VcGearConfig) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let c = unsafe { input(config)? };
		if c.ratios.is_null() || !(1..=64).contains(&c.count) || c.starting_gear > i32::MAX as u32 {
			return Err(VC_INVALID_ARGUMENT);
		}
		let ratios = unsafe { std::slice::from_raw_parts(c.ratios, c.count as usize) }.to_vec();
		let config = GearConfig::new(ratios, c.starting_gear as i32).map_err(|_| VC_INVALID_ARGUMENT)?;
		e.engine.set_gears(config);
		submitted(e)
	})
}
/// Set gears from JSON with ratios and a one-based starting_gear.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_gears_json(engine: *const VcEngine, json: *const c_char) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let config: GearConfig = serde_json::from_str(unsafe { text(json)? }).map_err(|_| VC_INVALID_ARGUMENT)?;
		e.engine.set_gears(config);
		submitted(e)
	})
}
/// A target of 0..32767 W owns trainer ERG exclusively. NaN clears workout ownership.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_workout_power(engine: *const VcEngine, watts: f64) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		e.engine
			.set_workout_power(if watts.is_nan() { None } else { Some(watts) })
			.map_err(|_| VC_INVALID_ARGUMENT)?;
		submitted(e)
	})
}
/// Update road conditions. NULL ends the ride and neutralizes trainer load.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_ride(engine: *const VcEngine, ride: *const VcRide) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let ride = if ride.is_null() {
			None
		} else {
			let r = unsafe { input(ride)? };
			if !r.gradient.is_finite()
				|| !finite(r.rolling_resistance, 0.0, limits::MAX_CRR)
				|| !finite(r.slope_scale, 0.0, f64::MAX)
				|| !finite(r.mass_kg, 40.0, 200.0)
				|| !finite(r.drag_area_m2, 0.0, limits::MAX_WIND_RESISTANCE / velocore::shifting::AIR_DENSITY)
			{
				return Err(VC_INVALID_ARGUMENT);
			}
			Some(Ride {
				gradient: r.gradient,
				rolling_resistance: r.rolling_resistance,
				slope_scale: r.slope_scale,
				mass_kg: r.mass_kg,
				drag_area_m2: r.drag_area_m2,
			})
		};
		e.engine.set_ride(ride);
		submitted(e)
	})
}
/// Set an external ratio in 0.1..100. Zero or NaN clears it.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_external_ratio(engine: *const VcEngine, ratio: f64) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		if ratio != 0.0 && !ratio.is_nan() && !finite(ratio, 0.1, 100.0) {
			return Err(VC_INVALID_ARGUMENT);
		}
		e.engine
			.set_external_ratio(if ratio == 0.0 || ratio.is_nan() { None } else { Some(ratio) });
		submitted(e)
	})
}
/// Shift by -64..64 gears, clamping at the configured drivetrain ends.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_shift(engine: *const VcEngine, delta: i32) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		if !(-64..=64).contains(&delta) {
			return Err(VC_INVALID_ARGUMENT);
		}
		e.engine.shift(delta);
		submitted(e)
	})
}
/// Select a one-based gear in 1..64, clamping to the configured count.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_gear(engine: *const VcEngine, gear: i32) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		if !(1..=64).contains(&gear) {
			return Err(VC_INVALID_ARGUMENT);
		}
		e.engine.set_gear(gear);
		submitted(e)
	})
}
/// Enable or disable network discovery. The boolean must be 0 or 1.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_network_discovery(engine: *const VcEngine, on: u8) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		if on > 1 {
			return Err(VC_INVALID_ARGUMENT);
		}
		if on != 0 && !cfg!(feature = "network") {
			return Err(VC_UNSUPPORTED);
		}
		e.engine.set_network_discovery(on != 0);
		submitted(e)
	})
}
/// Set nonempty application id and version strings.
/// # Safety
/// Pointers and handle lifetimes must satisfy the contract in `docs/c-api.md`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_set_app(engine: *const VcEngine, id: *const c_char, version: *const c_char) -> VcStatus {
	boundary(|| {
		let e = unsafe { active(engine)? };
		let (id, version) = (unsafe { text(id)? }, unsafe { text(version)? });
		if id.is_empty() || version.is_empty() {
			return Err(VC_INVALID_ARGUMENT);
		}
		e.engine.set_app(id, version);
		submitted(e)
	})
}

#[cfg(test)]
mod tests;
