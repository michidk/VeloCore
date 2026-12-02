use super::*;
use std::mem::{MaybeUninit, offset_of};
use std::ptr::{null, null_mut};
use std::time::Instant;

struct Rig(*mut VcEngine);
impl Rig {
	fn new() -> Self {
		let options = VcEngineOptions {
			flags: VC_SIMULATED,
			..Default::default()
		};
		let mut e = null_mut();
		assert_eq!(unsafe { vc_create(&options, &mut e) }, VC_OK);
		assert!(!e.is_null());
		Self(e)
	}
	fn snapshot(&self) -> VcSnapshot {
		let mut s = VcSnapshot::default();
		assert_eq!(unsafe { vc_snapshot(self.0, &mut s) }, VC_OK);
		s
	}
}
impl Drop for Rig {
	fn drop(&mut self) {
		assert_eq!(unsafe { vc_destroy(&mut self.0) }, VC_OK);
	}
}
fn until(mut condition: impl FnMut() -> bool) {
	let end = Instant::now() + Duration::from_secs(4);
	while !condition() {
		assert!(Instant::now() < end, "simulation timed out");
		std::thread::sleep(Duration::from_millis(10));
	}
}

#[test]
fn abi_layout_and_defaults() {
	assert_eq!(vc_abi_version(), 4);
	assert_eq!(vc_snapshot_size(), 136);
	assert_eq!(size_of::<VcEngineOptions>(), 16);
	assert_eq!(size_of::<VcSettings>(), 40);
	assert_eq!(size_of::<VcRide>(), 48);
	assert_eq!(size_of::<VcGearConfig>(), 24);
	assert_eq!(size_of::<VcRoleStatus>(), 8);
	assert_eq!(offset_of!(VcSnapshot, roles), 12);
	assert_eq!(offset_of!(VcSnapshot, power_watts), 48);
	assert_eq!(offset_of!(VcSnapshot, gear), 80);
	assert_eq!(offset_of!(VcSnapshot, gear_ratio), 88);
	assert_eq!(offset_of!(VcSnapshot, acknowledged_grade_percent), 128);
	unsafe {
		let mut options = MaybeUninit::<VcEngineOptions>::uninit();
		assert_eq!(vc_options_init(options.as_mut_ptr(), 16), VC_OK);
		let options = options.assume_init();
		assert_eq!(options.abi_version, 4);
		assert_eq!(options.reserved, 0);
		let mut settings = MaybeUninit::<VcSettings>::uninit();
		assert_eq!(vc_settings_init(settings.as_mut_ptr(), 40), VC_OK);
		let settings = settings.assume_init();
		assert_eq!(settings.control_mode, 0);
		assert_eq!(settings.intensity, 1.0);
		assert_eq!(settings.reserved, 0);
		assert_eq!(
			CStr::from_ptr(vc_status_message(VC_INVALID_ARGUMENT)).to_str().unwrap(),
			"Invalid argument"
		);
	}
}

#[test]
fn truncated_and_newer_structures_do_not_touch_unknown_memory() {
	let rig = Rig::new();
	unsafe {
		let h = VcHeader {
			struct_size: 8,
			abi_version: 4,
		};
		assert_eq!(vc_set_settings(rig.0, (&h as *const VcHeader).cast()), VC_INCOMPATIBLE_ABI);
		let options = VcEngineOptions {
			abi_version: 99,
			..Default::default()
		};
		let mut e = null_mut();
		assert_eq!(vc_create(&options, &mut e), VC_INCOMPATIBLE_ABI);
		assert!(e.is_null());
		#[repr(C)]
		struct Extended {
			snapshot: VcSnapshot,
			tail: [u8; 16],
		}
		let mut extended = Extended {
			snapshot: VcSnapshot::default(),
			tail: [0xa5; 16],
		};
		extended.snapshot.struct_size = size_of::<Extended>() as u32;
		assert_eq!(vc_snapshot(rig.0, &mut extended.snapshot), VC_OK);
		assert_eq!(extended.snapshot.struct_size, size_of::<Extended>() as u32);
		assert_eq!(extended.tail, [0xa5; 16]);
		let mut extended_options = [0u32; 8];
		extended_options[0] = 32;
		extended_options[1] = 4;
		extended_options[2] = VC_SIMULATED;
		assert_eq!(vc_create(extended_options.as_ptr().cast(), &mut e), VC_OK);
		assert_eq!(vc_destroy(&mut e), VC_OK);
	}
}

#[test]
fn invalid_inputs_are_reported_and_configuration_survives() {
	let rig = Rig::new();
	unsafe {
		assert_eq!(vc_scan(null(), 100), VC_INVALID_ARGUMENT);
		assert_eq!(vc_scan(rig.0, 0), VC_INVALID_ARGUMENT);
		assert_eq!(vc_connect_bluetooth(rig.0, 9, c"trainer".as_ptr()), VC_INVALID_ARGUMENT);
		assert_eq!(vc_connect_bluetooth(rig.0, 0, c"".as_ptr()), VC_INVALID_ARGUMENT);
		assert_eq!(vc_connect(rig.0, 0, c"{".as_ptr()), VC_INVALID_ARGUMENT);
		let bad_utf8 = [0xff_u8, 0];
		assert_eq!(vc_remember(rig.0, 0, bad_utf8.as_ptr().cast()), VC_INVALID_ARGUMENT);
		assert_eq!(vc_remember(rig.0, 0, null()), VC_OK);
		assert_eq!(vc_network_discovery(rig.0, 2), VC_INVALID_ARGUMENT);
		assert_eq!(vc_set_workout_power(rig.0, f64::INFINITY), VC_INVALID_ARGUMENT);
		assert_eq!(vc_set_external_ratio(rig.0, -1.0), VC_INVALID_ARGUMENT);
		assert_eq!(vc_shift(rig.0, i32::MAX), VC_INVALID_ARGUMENT);
		let mut s = VcSettings {
			control_mode: 2,
			..Default::default()
		};
		assert_eq!(vc_set_settings(rig.0, &s), VC_INVALID_ARGUMENT);
		s = VcSettings::default();
		s.resistance_enabled = 2;
		assert_eq!(vc_set_settings(rig.0, &s), VC_INVALID_ARGUMENT);
		s = VcSettings::default();
		s.intensity = f64::NAN;
		assert_eq!(vc_set_settings(rig.0, &s), VC_INVALID_ARGUMENT);
		let r = VcRide {
			mass_kg: -1.0,
			..Default::default()
		};
		assert_eq!(vc_set_ride(rig.0, &r), VC_INVALID_ARGUMENT);
		let ratios = [0.8, 1.3, 2.0];
		let mut gears = VcGearConfig {
			struct_size: size_of::<VcGearConfig>() as u32,
			abi_version: VC_ABI_VERSION,
			ratios: ratios.as_ptr(),
			count: 3,
			starting_gear: 2,
		};
		assert_eq!(vc_set_gears(rig.0, &gears), VC_OK);
		until(|| rig.snapshot().gear_ratio == 1.3);
		gears.count = 0;
		assert_eq!(vc_set_gears(rig.0, &gears), VC_INVALID_ARGUMENT);
		assert_eq!(rig.snapshot().gear_ratio, 1.3);
		assert_eq!(
			vc_set_gears_json(rig.0, c"{\"ratios\":[2,1],\"starting_gear\":1}".as_ptr()),
			VC_INVALID_ARGUMENT
		);
	}
}

#[test]
fn event_probes_and_short_buffers_do_not_consume_or_write() {
	let rig = Rig::new();
	unsafe {
		assert_eq!(vc_connect_bluetooth(rig.0, 0, c"trainer".as_ptr()), VC_OK);
		until(|| rig.snapshot().cadence_rpm == 90.0);
		let mut needed = 0;
		assert_eq!(vc_next_event(rig.0, null_mut(), 0, &mut needed), VC_BUFFER_TOO_SMALL);
		assert!(needed > 1);
		let original = needed;
		assert_eq!(vc_next_event(rig.0, null_mut(), usize::MAX, &mut needed), VC_INVALID_ARGUMENT);
		let mut short = [0x7f_i8; 1];
		assert_eq!(vc_next_event(rig.0, short.as_mut_ptr().cast(), 1, &mut needed), VC_BUFFER_TOO_SMALL);
		assert_eq!(short, [0x7f]);
		assert_eq!(needed, original);
		let mut buf = vec![0u8; needed];
		assert_eq!(vc_next_event(rig.0, buf.as_mut_ptr().cast(), buf.len(), &mut needed), VC_OK);
		assert!(serde_json::from_slice::<serde_json::Value>(&buf[..needed - 1]).is_ok());
		assert_eq!(buf[needed - 1], 0);
		assert_eq!(vc_devices(rig.0, null_mut(), 0, null_mut()), VC_INVALID_ARGUMENT);
		loop {
			let status = vc_next_event(rig.0, buf.as_mut_ptr().cast(), buf.len(), &mut needed);
			if status == VC_NO_EVENT {
				assert_eq!(needed, 0);
				break;
			}
			assert!(status == VC_OK || status == VC_BUFFER_TOO_SMALL);
			buf.resize(needed.max(buf.len()), 0);
		}
	}
}

#[test]
fn concurrent_calls_and_exclusive_repeatable_destruction() {
	let mut rig = Rig::new();
	let e = unsafe { &*rig.0 };
	std::thread::scope(|scope| {
		for _ in 0..4 {
			scope.spawn(|| {
				for _ in 0..20 {
					assert_eq!(unsafe { vc_shift(e, 0) }, VC_OK);
					let mut s = VcSnapshot::default();
					assert_eq!(unsafe { vc_snapshot(e, &mut s) }, VC_OK);
				}
			});
		}
	});
	unsafe {
		assert_eq!(vc_create(&VcEngineOptions::default(), &mut rig.0), VC_INVALID_ARGUMENT);
		assert_eq!(vc_destroy(&mut rig.0), VC_OK);
		assert!(rig.0.is_null());
		assert_eq!(vc_destroy(&mut rig.0), VC_OK);
		assert_eq!(vc_destroy(null_mut()), VC_INVALID_ARGUMENT);
	}
}

#[test]
fn panic_boundary_reports_internal_failure() {
	assert_eq!(boundary(|| panic!("test panic")), VC_INTERNAL_ERROR);
}

#[test]
fn closed_engines_return_a_distinct_status() {
	let rig = Rig::new();
	let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
	runtime.block_on(unsafe { &*rig.0 }.engine.shutdown());
	until(|| unsafe { &*rig.0 }.engine.is_closed());
	assert_eq!(unsafe { vc_shift(rig.0, 1) }, VC_CLOSED);
}
