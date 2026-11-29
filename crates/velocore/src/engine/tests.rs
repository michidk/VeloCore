//! The engine against simulated devices, with tokio's paused clock so retries and timeouts run instantly.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::unbounded_channel;

use super::fake::FakeTransport;
use super::*;

fn engine() -> (Handle, FakeTransport) {
	let (tx, rx) = unbounded_channel();
	let fake = FakeTransport::new(tx);
	(start(Arc::new(fake.clone()), rx), fake)
}

fn ble(id: &str) -> DeviceRef {
	DeviceRef::Bluetooth {
		id: id.into(),
		name: String::new(),
	}
}

async fn wait(ms: u64) {
	tokio::time::sleep(Duration::from_millis(ms)).await;
}

fn state(handle: &Handle, role: Role) -> u8 {
	handle.snapshot().role(role).state
}

const CONNECTED: u8 = ConnectionState::Connected as u8;

const HILL: Ride = Ride {
	gradient: 0.05,
	rolling_resistance: 0.004,
	slope_scale: 1.0,
	mass_kg: 85.0,
	drag_area_m2: 0.0,
};

#[tokio::test(start_paused = true)]
async fn roles_share_one_link() {
	let (handle, fake) = engine();
	handle.connect(Role::Trainer, ble("trainer"));
	handle.connect(Role::PowerMeter, ble("trainer"));
	wait(2_000).await;
	assert_eq!(
		fake.state.lock().unwrap().connect_attempts,
		["trainer"],
		"roles on one device share a single connection attempt"
	);
	assert!(state(&handle, Role::Trainer) == CONNECTED && state(&handle, Role::PowerMeter) == CONNECTED);
	let snapshot = handle.snapshot();
	assert_eq!(snapshot.power_watts, 125.0, "a fresh power meter wins over the trainer's own power");
	assert_eq!((snapshot.cadence_rpm, snapshot.speed_kmh), (90.0, 30.0));
	assert_eq!(snapshot.heart_rate_bpm, 82.0, "the trainer relays a heart rate without a strap");

	handle.disconnect(Role::PowerMeter);
	wait(1_000).await;
	assert!(
		fake.state.lock().unwrap().connected.contains("trainer"),
		"one role letting go keeps the link for the others"
	);
	assert_eq!(handle.snapshot().power_watts, 120.0, "the trainer's power is the fallback");
	handle.disconnect(Role::Trainer);
	wait(1_000).await;
	assert!(
		fake.state.lock().unwrap().connected.is_empty(),
		"the last role letting go closes the link"
	);
	assert!(handle.snapshot().power_watts.is_nan(), "no source means no power, not zero");
}

#[tokio::test(start_paused = true)]
async fn trainer_follows_the_ride_and_returns_to_flat() {
	let (handle, fake) = engine();
	handle.set_settings(Settings {
		virtual_shifting: false,
		grade_smoothing_s: 0.0,
		..Settings::default()
	});
	handle.connect(Role::Trainer, ble("trainer"));
	wait(1_000).await;
	assert_eq!(handle.snapshot().trainer_control, Support::Supported as u8);
	handle.set_ride(Some(HILL));
	wait(1_000).await;
	let writes = fake.state.lock().unwrap().control_writes.clone();
	assert_eq!(
		&writes[..2],
		[vec![0x00], vec![0x07]],
		"control is requested and started before the first target"
	);
	assert_eq!(fake.state.lock().unwrap().grade_percent, 5.0);
	assert_eq!(handle.snapshot().acknowledged_grade_percent, 5.0);
	handle.set_ride(None);
	wait(1_000).await;
	assert_eq!(
		fake.state.lock().unwrap().grade_percent,
		0.0,
		"the trainer goes back to a flat road"
	);
}

#[tokio::test(start_paused = true)]
async fn virtual_gears_change_the_load() {
	let (handle, fake) = engine();
	handle.set_settings(Settings {
		grade_smoothing_s: 0.0,
		..Settings::default()
	});
	handle.connect(Role::Trainer, ble("trainer"));
	handle.connect(Role::Controller, ble("controller"));
	handle.set_ride(Some(Ride { gradient: 0.0, ..HILL }));
	wait(2_000).await;
	let low = fake.state.lock().unwrap().grade_percent;
	fake.press(obc::BUTTON_SHIFT_UP, 1);
	fake.press(obc::BUTTON_SHIFT_UP, 0);
	fake.press(obc::BUTTON_SHIFT_UP, 1);
	wait(1_000).await;
	assert_eq!(handle.snapshot().gear, 8, "one gear per press");
	let high = fake.state.lock().unwrap().grade_percent;
	assert!(high > low, "a harder gear asks for more: {low} then {high}");
	let events: Vec<Event> = std::iter::from_fn(|| handle.poll_event()).collect();
	assert!(events.iter().any(|e| matches!(e, Event::Gear { gear: 8, delta: 1, .. })));
	fake.press(obc::BUTTON_MENU, 1);
	wait(100).await;
	assert_eq!(handle.poll_event(), Some(Event::Press { button: obc::BUTTON_MENU }));
}

#[tokio::test(start_paused = true)]
async fn a_lost_link_reaches_every_role_and_reconnects() {
	let (handle, fake) = engine();
	handle.connect(Role::Trainer, ble("trainer"));
	handle.connect(Role::PowerMeter, ble("trainer"));
	wait(1_000).await;
	while handle.poll_event().is_some() {}
	fake.drop_link("trainer");
	wait(100).await;
	let lost: Vec<Role> = std::iter::from_fn(|| handle.poll_event())
		.filter_map(|e| match e {
			Event::Role {
				role,
				state: ConnectionState::Disconnected,
				error: Some(ErrorKind::Lost),
				..
			} => Some(role),
			_ => None,
		})
		.collect();
	assert_eq!(
		lost,
		[Role::Trainer, Role::PowerMeter],
		"link loss reaches every role on the device"
	);
	wait(10_000).await;
	assert!(
		state(&handle, Role::Trainer) == CONNECTED && state(&handle, Role::PowerMeter) == CONNECTED,
		"remembered devices come back"
	);
	assert_eq!(fake.state.lock().unwrap().connect_attempts.len(), 2, "the reconnect is shared too");
}

#[tokio::test(start_paused = true)]
async fn deliberate_disconnects_and_pairing_failures_are_not_retried() {
	let (handle, fake) = engine();
	handle.connect(Role::HeartRate, ble("strap"));
	wait(1_000).await;
	handle.disconnect(Role::HeartRate);
	wait(60_000).await;
	assert_eq!(
		fake.state.lock().unwrap().connect_attempts.len(),
		1,
		"a manual disconnect suppresses reconnecting"
	);

	fake.state.lock().unwrap().refuse = Some("PAIRING_TIMEOUT: the user did not answer".into());
	handle.connect(Role::HeartRate, ble("strap"));
	wait(60_000).await;
	assert_eq!(handle.snapshot().role(Role::HeartRate).error, ErrorKind::PairingTimeout as i32);
	assert_eq!(
		fake.state.lock().unwrap().connect_attempts.len(),
		2,
		"pairing ceremonies are not repeated in the background"
	);

	fake.state.lock().unwrap().refuse = None;
	handle.connect(Role::HeartRate, ble("strap"));
	wait(2_000).await;
	assert_eq!(
		state(&handle, Role::HeartRate),
		CONNECTED,
		"a manual retry connects after a pairing failure"
	);
	assert_eq!(handle.snapshot().heart_rate_bpm, 72.0);
}

#[tokio::test(start_paused = true)]
async fn wrong_and_missing_devices_are_reported() {
	let (handle, _fake) = engine();
	handle.connect(Role::HeartRate, ble("pedals"));
	wait(1_000).await;
	assert_eq!(handle.snapshot().role(Role::HeartRate).error, ErrorKind::MissingService as i32);
	handle.connect(Role::Trainer, ble("ghost"));
	wait(16_000).await;
	assert_eq!(handle.snapshot().role(Role::Trainer).error, ErrorKind::NotFound as i32);
	assert_eq!(handle.snapshot().scanning, 1, "a remembered device is looked for again");
	handle.disconnect(Role::Trainer);
	wait(16_000).await;
	assert_eq!(handle.snapshot().scanning, 0, "the scan stops once nobody looks for the device");
}

#[tokio::test(start_paused = true)]
async fn scans_list_devices_with_their_roles() {
	let (handle, _fake) = engine();
	handle.scan(Duration::from_secs(5));
	wait(200).await;
	assert_eq!(handle.snapshot().scanning, 1);
	let devices = handle.devices();
	let roles = |id: &str| devices.iter().find(|d| d.device == ble_named(id)).map(|d| d.roles.clone());
	assert_eq!(roles("trainer"), Some(vec![Role::Trainer, Role::PowerMeter]));
	assert_eq!(roles("controller"), Some(vec![Role::Controller]));
	wait(6_000).await;
	assert_eq!(handle.snapshot().scanning, 0, "scans stop by themselves");
	let json = serde_json::to_string(&devices[0]).unwrap();
	assert!(json.contains("\"transport\":\"bluetooth\"") && json.contains("\"roles\""), "{json}");
}

fn ble_named(id: &str) -> DeviceRef {
	let name = match id {
		"trainer" => "Simulated trainer",
		"controller" => "Simulated controller",
		_ => "",
	};
	DeviceRef::Bluetooth {
		id: id.into(),
		name: name.into(),
	}
}

#[tokio::test(start_paused = true)]
async fn shutdown_leaves_the_trainer_flat_and_closes_links() {
	let (handle, fake) = engine();
	handle.set_settings(Settings {
		virtual_shifting: false,
		grade_smoothing_s: 0.0,
		..Settings::default()
	});
	handle.connect(Role::Trainer, ble("trainer"));
	wait(1_000).await;
	handle.set_ride(Some(HILL));
	wait(1_000).await;
	handle.shutdown().await;
	let s = fake.state.lock().unwrap();
	assert_eq!(s.grade_percent, 0.0);
	assert!(s.connected.is_empty());
}

#[cfg(feature = "network")]
#[tokio::test]
async fn network_controllers_connect_over_tcp() {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let port = listener.local_addr().unwrap().port();
	let (handle, _fake) = engine();
	handle.set_app("Game", "1.2");
	handle.connect(
		Role::Controller,
		DeviceRef::Network {
			key: format!("tcp:127.0.0.1:{port}"),
			name: "Phone".into(),
			host: "127.0.0.1".into(),
			port,
		},
	);
	let (mut socket, _) = listener.accept().await.unwrap();
	let mut info = vec![0u8; 12 + obc::SUPPORTED_BUTTONS.len()];
	socket.read_exact(&mut info).await.unwrap();
	assert_eq!(
		info,
		obc::encode_app_info("Game", "1.2", &obc::SUPPORTED_BUTTONS),
		"the device is told who is listening"
	);
	// A shift press and a steering angle glued into one read.
	socket.write_all(&[1, 1, 1, 1, 0x1B, 148]).await.unwrap();
	wait(300).await;
	let snapshot = handle.snapshot();
	assert_eq!(snapshot.role(Role::Controller).state, CONNECTED);
	assert_eq!((snapshot.gear, snapshot.steering_angle_deg), (7, 10.0));
	while handle.poll_event().is_some() {}
	drop(socket);
	wait(300).await;
	let events: Vec<Event> = std::iter::from_fn(|| handle.poll_event()).collect();
	let closed = events.iter().any(|e| {
		matches!(
			e,
			Event::Role {
				error: Some(ErrorKind::Closed),
				..
			}
		)
	});
	assert!(closed, "the player learns the device closed the connection");
	assert!(
		handle.snapshot().steering_angle_deg.is_nan(),
		"nothing stays pressed when the device goes away"
	);
}

#[tokio::test(start_paused = true)]
async fn erg_tracks_virtual_gears_cadence_terrain_and_workout_ownership() {
	let (handle, fake) = engine();
	handle.set_settings(Settings {
		control_mode: ControlMode::Erg,
		grade_smoothing_s: 0.0,
		..Settings::default()
	});
	handle.set_gears(GearConfig::new(vec![1.0, 2.0, 3.0], 2).unwrap());
	handle.connect(Role::Trainer, ble("trainer"));
	handle.set_ride(Some(HILL));
	wait(2000).await;
	let initial = fake.state.lock().unwrap().target_power;
	assert!(initial > 0);
	assert_eq!(handle.snapshot().gear, 2);
	assert_eq!(handle.diagnostics().unwrap().active_mode, Some(ControlMode::Erg));
	handle.shift(1);
	wait(1000).await;
	let higher = fake.state.lock().unwrap().target_power;
	assert!(higher > initial);
	fake.state.lock().unwrap().cadence_rpm = 60.0;
	wait(1000).await;
	assert!(fake.state.lock().unwrap().target_power < higher);
	handle.set_ride(Some(Ride { gradient: 0.0, ..HILL }));
	wait(1000).await;
	assert!(fake.state.lock().unwrap().target_power < initial);
	handle.set_workout_power(Some(234.0)).unwrap();
	wait(500).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 234);
	assert_eq!(handle.diagnostics().unwrap().owner, ControlOwner::Workout);
	let count = fake.state.lock().unwrap().control_writes.len();
	handle.shift(-2);
	handle.set_ride(Some(HILL));
	wait(1000).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 234);
	assert_eq!(fake.state.lock().unwrap().control_writes.len(), count, "workout targets are paced");
	handle.set_workout_power(None).unwrap();
	wait(500).await;
	assert_ne!(fake.state.lock().unwrap().target_power, 234);
	fake.state
		.lock()
		.unwrap()
		.subscriptions
		.remove(&("trainer".to_owned(), ftms::INDOOR_BIKE_DATA));
	wait(4000).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 0, "stale cadence releases ERG load");
	fake.state
		.lock()
		.unwrap()
		.subscriptions
		.insert(("trainer".to_owned(), ftms::INDOOR_BIKE_DATA));
	fake.state.lock().unwrap().cadence_rpm = 0.0;
	wait(1000).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 0);
	handle.set_ride(None);
	wait(500).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 0);
	assert!(handle.set_workout_power(Some(f64::NAN)).is_err());
}

#[tokio::test(start_paused = true)]
async fn unsupported_mode_never_claims_activation_and_clears_previous_load() {
	let (handle, fake) = engine();
	fake.state.lock().unwrap().power_supported = false;
	handle.connect(Role::Trainer, ble("trainer"));
	handle.set_ride(Some(HILL));
	wait(2000).await;
	assert_ne!(fake.state.lock().unwrap().grade_percent, 0.0);
	handle.set_settings(Settings {
		control_mode: ControlMode::Erg,
		..Settings::default()
	});
	wait(500).await;
	let d = handle.diagnostics().unwrap();
	assert_eq!(d.support, Support::Unsupported);
	assert_eq!(d.active_mode, None);
	assert_eq!(d.selected_mode, ControlMode::Erg);
	assert_eq!(fake.state.lock().unwrap().grade_percent, 0.0);
	assert!(!fake.state.lock().unwrap().control_writes.iter().any(|w| w[0] == ftms::OP_SET_POWER));
	let count = fake.state.lock().unwrap().control_writes.len();
	wait(1000).await;
	assert_eq!(
		fake.state.lock().unwrap().control_writes.len(),
		count,
		"neutralizing does not flood the trainer"
	);
}

#[tokio::test(start_paused = true)]
async fn missing_ack_does_not_activate_erg() {
	let (handle, fake) = engine();
	fake.state.lock().unwrap().trainer_answers = false;
	handle.set_settings(Settings {
		control_mode: ControlMode::Erg,
		..Settings::default()
	});
	handle.connect(Role::Trainer, ble("trainer"));
	handle.set_ride(Some(HILL));
	wait(4000).await;
	assert_eq!(handle.diagnostics().unwrap().active_mode, None);
	assert_eq!(handle.diagnostics().unwrap().acknowledgements, 0);
}

#[tokio::test(start_paused = true)]
async fn erg_only_trainer_rejects_sim_and_workout_release_without_a_ride_is_neutral() {
	let (handle, fake) = engine();
	fake.state.lock().unwrap().simulation_supported = false;
	handle.set_settings(Settings {
		control_mode: ControlMode::Erg,
		..Settings::default()
	});
	handle.connect(Role::Trainer, ble("trainer"));
	handle.set_workout_power(Some(300.0)).unwrap();
	wait(2000).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 300);
	handle.set_workout_power(None).unwrap();
	wait(500).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 0);
	handle.set_ride(Some(HILL));
	wait(1000).await;
	assert!(fake.state.lock().unwrap().target_power > 0);
	handle.set_settings(Settings::default());
	wait(500).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 0);
	assert_eq!(handle.diagnostics().unwrap().support, Support::Unsupported);
	assert_eq!(handle.diagnostics().unwrap().active_mode, None);
}

#[tokio::test(start_paused = true)]
async fn suspension_discards_road_workout_and_telemetry_until_host_resumes() {
	let (handle, fake) = engine();
	handle.connect(Role::Trainer, ble("trainer"));
	handle.set_ride(Some(HILL));
	wait(2_000).await;
	handle.set_workout_power(Some(250.0)).unwrap();
	wait(1_000).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 250);
	fake.state
		.lock()
		.unwrap()
		.subscriptions
		.remove(&("trainer".into(), ftms::INDOOR_BIKE_DATA));
	handle.pause();
	wait(100).await;
	assert!(handle.snapshot().cadence_rpm.is_nan());
	wait(1_000).await;
	assert_eq!(fake.state.lock().unwrap().target_power, 0);
	assert_eq!(handle.diagnostics().unwrap().owner, ControlOwner::Road);
	handle.set_ride(Some(HILL));
	wait(1_000).await;
	assert_eq!(handle.diagnostics().unwrap().active_mode, Some(ControlMode::Sim));
}

#[tokio::test(start_paused = true)]
async fn suspension_releases_controller_inputs() {
	let (handle, fake) = engine();
	handle.connect(Role::Controller, ble("controller"));
	wait(1_000).await;
	fake.press(obc::BUTTON_BRAKE, 200);
	fake.press(obc::BUTTON_STEERING_ANGLE, 180);
	wait(100).await;
	assert!(handle.snapshot().brake > 0.0);
	assert!(handle.snapshot().steering > 0.0);
	handle.pause();
	wait(100).await;
	assert_eq!(handle.snapshot().brake, 0.0);
	assert_eq!(handle.snapshot().steering, 0.0);
	assert!(handle.snapshot().steering_angle_deg.is_nan());
}
