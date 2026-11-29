//! A host with custom gears, dynamic ERG and an exclusive workout interval. No game or hardware needed.
use std::time::Duration;
use velocore::{Backend, ControlMode, DeviceRef, Engine, GearConfig, Ride, Role, Settings};

fn main() -> Result<(), Box<dyn std::error::Error>> {
	let engine = Engine::new(Backend::Simulated)?;
	engine.set_gears(GearConfig::new(vec![0.8, 1.3, 2.0, 3.2], 2)?);
	engine.set_settings(Settings {
		control_mode: ControlMode::Erg,
		..Settings::default()
	});
	engine.connect(
		Role::Trainer,
		DeviceRef::Bluetooth {
			id: "trainer".into(),
			name: "Simulated trainer".into(),
		},
	);
	engine.set_ride(Some(Ride {
		gradient: 0.03,
		rolling_resistance: 0.004,
		slope_scale: 1.0,
		mass_kg: 85.0,
		drag_area_m2: 0.3,
	}));
	std::thread::sleep(Duration::from_secs(2));
	println!("Virtual road: {:?}", engine.diagnostics());
	engine.shift(1);
	std::thread::sleep(Duration::from_millis(500));
	engine.set_workout_power(Some(200.0))?;
	std::thread::sleep(Duration::from_millis(500));
	println!("Workout: {:?}", engine.diagnostics());
	engine.set_workout_power(None)?;
	std::thread::sleep(Duration::from_millis(500));
	println!("Road resumed: {:?}", engine.diagnostics());
	engine.set_ride(None);
	Ok(())
}
