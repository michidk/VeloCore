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
	pub header: VcHeader,
	pub flags: u32,
	pub reserved: u32,
}
impl Default for VcEngineOptions {
	fn default() -> Self {
		Self {
			header: VcHeader::of::<Self>(),
			flags: 0,
			reserved: 0,
		}
	}
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcSettings {
	pub header: VcHeader,
	pub resistance_enabled: u8,
	pub virtual_shifting: u8,
	pub auto_reconnect: u8,
	pub control_mode: u8,
	pub reserved: u32,
	pub intensity: f64,
	pub grade_smoothing_s: f64,
	pub wheel_circumference_m: f64,
}
impl Default for VcSettings {
	fn default() -> Self {
		let s = Settings::default();
		Self {
			header: VcHeader::of::<Self>(),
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
	pub header: VcHeader,
	pub gradient: f64,
	pub rolling_resistance: f64,
	pub slope_scale: f64,
	pub mass_kg: f64,
	pub drag_area_m2: f64,
}
impl Default for VcRide {
	fn default() -> Self {
		Self {
			header: VcHeader::of::<Self>(),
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
	pub header: VcHeader,
	pub ratios: *const f64,
	pub count: u32,
	pub starting_gear: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VcRoleStatus {
	pub state: u8,
	pub pairing: u8,
	pub reserved: [u8; 2],
	pub error: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VcSnapshot {
	pub header: VcHeader,
	pub bluetooth: u8,
	pub scanning: u8,
	pub network_discovery: u8,
	pub trainer_control: u8,
	pub roles: [VcRoleStatus; 4],
	pub reserved: u32,
	pub power_watts: f64,
	pub cadence_rpm: f64,
	pub speed_kmh: f64,
	pub heart_rate_bpm: f64,
	pub gear: i32,
	pub reserved_gear: u32,
	pub gear_ratio: f64,
	pub steering: f64,
	pub steering_angle_deg: f64,
	pub brake: f64,
	pub requested_grade_percent: f64,
	pub acknowledged_grade_percent: f64,
}
impl From<Snapshot> for VcSnapshot {
	fn from(s: Snapshot) -> Self {
		Self {
			header: VcHeader::of::<Self>(),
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
