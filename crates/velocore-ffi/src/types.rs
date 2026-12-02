//! ABI-owned layouts. Engine structs never cross the foreign boundary.
use velocore::{Settings, Snapshot};

pub type VcStatus = i32;
pub const VC_ABI_VERSION: u32 = 4;
pub const VC_JSON_VERSION: u32 = 1;
pub const VC_OK: VcStatus = 0;
pub const VC_NO_EVENT: VcStatus = 1;
pub const VC_BUFFER_TOO_SMALL: VcStatus = 2;
pub const VC_INVALID_ARGUMENT: VcStatus = -1;
pub const VC_INCOMPATIBLE_ABI: VcStatus = -2;
pub const VC_CLOSED: VcStatus = -3;
pub const VC_INTERNAL_ERROR: VcStatus = -4;
pub const VC_UNSUPPORTED: VcStatus = -5;
pub const VC_SIMULATED: u32 = 1;
pub const VC_FEATURE_BLE: u32 = 1;
pub const VC_FEATURE_NETWORK: u32 = 2;
pub const VC_FEATURE_SIMULATED: u32 = 4;

pub const VC_ROLE_TRAINER: u8 = 0;
pub const VC_ROLE_POWER_METER: u8 = 1;
pub const VC_ROLE_HEART_RATE: u8 = 2;
pub const VC_ROLE_CONTROLLER: u8 = 3;
pub const VC_DISCONNECTED: u8 = 0;
pub const VC_CONNECTING: u8 = 1;
pub const VC_CONNECTED: u8 = 2;
pub const VC_ERROR_NONE: i32 = 0;
pub const VC_ERROR_FAILED: i32 = 1;
pub const VC_ERROR_NOT_FOUND: i32 = 2;
pub const VC_ERROR_NO_ANSWER: i32 = 3;
pub const VC_ERROR_REFUSED: i32 = 4;
pub const VC_ERROR_UNKNOWN_HOST: i32 = 5;
/// remove the pairing in the system settings and pair again
pub const VC_ERROR_PAIRING_STALE: i32 = 6;
pub const VC_ERROR_PAIRING_TIMEOUT: i32 = 7;
pub const VC_ERROR_PAIRING_REJECTED: i32 = 8;
pub const VC_ERROR_PAIRING_FAILED: i32 = 9;
pub const VC_ERROR_DISCOVERY_FAILED: i32 = 10;
pub const VC_ERROR_AUTHENTICATION: i32 = 11;
/// the device cannot take this role
pub const VC_ERROR_MISSING_SERVICE: i32 = 12;
pub const VC_ERROR_LOST: i32 = 13;
pub const VC_ERROR_CLOSED: i32 = 14;
/// no usable Bluetooth adapter
pub const VC_ERROR_UNAVAILABLE: i32 = 15;
pub const VC_ERROR_UNSUPPORTED: i32 = 16;
pub const VC_ERROR_PERMISSION_DENIED: i32 = 17;
pub const VC_ERROR_CANCELLED: i32 = 18;
pub const VC_MODE_SIM: u8 = 0;
pub const VC_MODE_ERG: u8 = 1;
pub const VC_CONTROL_NONE: u8 = 0;
pub const VC_CONTROL_INITIALISING: u8 = 1;
pub const VC_CONTROL_UNSUPPORTED: u8 = 2;
pub const VC_CONTROL_SUPPORTED: u8 = 3;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcHeader {
	pub struct_size: u32,
	pub abi_version: u32,
}
impl VcHeader {
	pub fn of<T>() -> Self {
		Self {
			struct_size: size_of::<T>() as u32,
			abi_version: VC_ABI_VERSION,
		}
	}
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcEngineOptions {
	pub struct_size: u32,
	pub abi_version: u32,
	/// VC_SIMULATED or 0 for native hardware
	pub flags: u32,
	/// must remain zero
	pub reserved: u32,
}
impl Default for VcEngineOptions {
	fn default() -> Self {
		Self {
			struct_size: size_of::<Self>() as u32,
			abi_version: VC_ABI_VERSION,
			flags: 0,
			reserved: 0,
		}
	}
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcSettings {
	pub struct_size: u32,
	pub abi_version: u32,
	/// booleans must be 0 or 1
	pub resistance_enabled: u8,
	pub virtual_shifting: u8,
	pub auto_reconnect: u8,
	/// VC_MODE_SIM default; VC_MODE_ERG is dynamic road power
	pub control_mode: u8,
	/// must remain zero
	pub reserved: u32,
	/// 0..2
	pub intensity: f64,
	/// 0..5 seconds
	pub grade_smoothing_s: f64,
	/// 1..3 metres
	pub wheel_circumference_m: f64,
}
impl Default for VcSettings {
	fn default() -> Self {
		let s = Settings::default();
		Self {
			struct_size: size_of::<Self>() as u32,
			abi_version: VC_ABI_VERSION,
			resistance_enabled: s.resistance_enabled as u8,
			virtual_shifting: s.virtual_shifting as u8,
			auto_reconnect: s.auto_reconnect as u8,
			control_mode: s.control_mode as u8,
			reserved: 0,
			intensity: s.intensity,
			grade_smoothing_s: s.grade_smoothing_s,
			wheel_circumference_m: s.wheel_circumference_m,
		}
	}
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcRide {
	pub struct_size: u32,
	pub abi_version: u32,
	/// finite rise/run: 0.1 is 10%; outgoing trainer grade is clamped
	pub gradient: f64,
	/// 0..0.0255
	pub rolling_resistance: f64,
	/// finite, nonnegative
	pub slope_scale: f64,
	/// 40..200
	pub mass_kg: f64,
	/// 0..(2.55/1.225); zero uses the trainer wind coefficient
	pub drag_area_m2: f64,
}
impl Default for VcRide {
	fn default() -> Self {
		Self {
			struct_size: size_of::<Self>() as u32,
			abi_version: VC_ABI_VERSION,
			gradient: 0.0,
			rolling_resistance: 0.004,
			slope_scale: 1.0,
			mass_kg: 85.0,
			drag_area_m2: 0.0,
		}
	}
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcGearConfig {
	pub struct_size: u32,
	pub abi_version: u32,
	/// copied before return; strictly increasing, each 0.1..100
	pub ratios: *const f64,
	/// 1..64
	pub count: u32,
	/// one-based, 1..count
	pub starting_gear: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VcRoleStatus {
	/// VC_DISCONNECTED/CONNECTING/CONNECTED
	pub state: u8,
	pub pairing: u8,
	/// must remain zero
	pub reserved: [u8; 2],
	/// VC_ERROR_*; distinct from synchronous VcStatus
	pub error: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcSnapshot {
	pub struct_size: u32,
	pub abi_version: u32,
	/// 0 opening, 1 available, 2 unavailable
	pub bluetooth: u8,
	pub scanning: u8,
	pub network_discovery: u8,
	/// VC_CONTROL_*
	pub trainer_control: u8,
	/// indexed by VC_ROLE_*
	pub roles: [VcRoleStatus; 4],
	/// must remain zero
	pub reserved: u32,
	/// missing measurements are NaN, never stale zeroes
	pub power_watts: f64,
	pub cadence_rpm: f64,
	/// measured trainer speed; virtual vehicle speed belongs to the host
	pub speed_kmh: f64,
	pub heart_rate_bpm: f64,
	pub gear: i32,
	pub reserved_gear: u32,
	pub gear_ratio: f64,
	/// -1 left..+1 right
	pub steering: f64,
	/// positive right, NaN when unavailable
	pub steering_angle_deg: f64,
	/// 0..1
	pub brake: f64,
	pub requested_grade_percent: f64,
	pub acknowledged_grade_percent: f64,
}
impl From<Snapshot> for VcSnapshot {
	fn from(s: Snapshot) -> Self {
		Self {
			struct_size: size_of::<Self>() as u32,
			abi_version: VC_ABI_VERSION,
			bluetooth: s.bluetooth,
			scanning: s.scanning,
			network_discovery: s.network_discovery,
			trainer_control: s.trainer_control,
			roles: s.roles.map(|r| VcRoleStatus {
				state: r.state,
				pairing: r.pairing,
				reserved: [0; 2],
				error: r.error,
			}),
			reserved: 0,
			power_watts: s.power_watts,
			cadence_rpm: s.cadence_rpm,
			speed_kmh: s.speed_kmh,
			heart_rate_bpm: s.heart_rate_bpm,
			gear: s.gear,
			reserved_gear: 0,
			gear_ratio: s.gear_ratio,
			steering: s.steering,
			steering_angle_deg: s.steering_angle_deg,
			brake: s.brake,
			requested_grade_percent: s.requested_grade_percent,
			acknowledged_grade_percent: s.acknowledged_grade_percent,
		}
	}
}
impl Default for VcSnapshot {
	fn default() -> Self {
		Snapshot::default().into()
	}
}
