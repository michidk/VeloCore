//! Try trainers, sensors and controllers without a game.

use std::io::BufRead;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use velocore::{Backend, DeviceRef, Engine, Event, Ride, Role, Snapshot};

const USAGE: &str = "usage:
  velocore scan [--seconds N] [--simulated]
  velocore ride [--simulated] [--trainer ID] [--power ID] [--heart ID] [--controller ID] [--controller-tcp HOST:PORT] [--grade PERCENT]

While riding, type a line and press enter:
  + / -        shift up or down
  g PERCENT    set the road grade
  q            stop (the trainer returns to a flat road)

--simulated uses the devices trainer, strap, pedals and controller.";

fn main() {
	let args: Vec<String> = std::env::args().skip(1).collect();
	let result = match args.first().map(String::as_str) {
		Some("scan") => scan(&args[1..]),
		Some("ride") => ride(&args[1..]),
		_ => Err(USAGE.to_owned()),
	};
	if let Err(message) = result {
		eprintln!("{message}");
		std::process::exit(2);
	}
}

/// Reads `--name value` options; flags without a value map to an empty string.
fn options(args: &[String]) -> Result<Vec<(String, String)>, String> {
	let mut out = Vec::new();
	let mut it = args.iter().peekable();
	while let Some(arg) = it.next() {
		let name = arg
			.strip_prefix("--")
			.ok_or_else(|| format!("unexpected argument {arg}\n\n{USAGE}"))?;
		let value = if name == "simulated" {
			String::new()
		} else {
			it.next().ok_or_else(|| format!("--{name} needs a value"))?.clone()
		};
		out.push((name.to_owned(), value));
	}
	Ok(out)
}

fn engine(simulated: bool) -> Result<Engine, String> {
	let engine = Engine::new(if simulated { Backend::Simulated } else { Backend::Bluetooth }).map_err(|e| e.to_string())?;
	engine.set_app("velocore-cli", env!("CARGO_PKG_VERSION"));
	Ok(engine)
}

fn scan(args: &[String]) -> Result<(), String> {
	let options = options(args)?;
	let seconds: u64 = options
		.iter()
		.find(|(n, _)| n == "seconds")
		.map(|(_, v)| v.parse())
		.transpose()
		.map_err(|_| "--seconds needs a number")?
		.unwrap_or(10);
	let engine = engine(options.iter().any(|(n, _)| n == "simulated"))?;
	engine.scan(Duration::from_secs(seconds));
	engine.set_network_discovery(true);
	std::thread::sleep(Duration::from_secs(seconds));
	if engine.snapshot().bluetooth == 2 {
		eprintln!("Bluetooth is unavailable; only network controllers can be listed.");
	}
	for device in engine.devices() {
		let rssi = device.rssi.map(|r| format!("{r} dBm")).unwrap_or_default();
		let roles: Vec<String> = device.roles.iter().map(|r| format!("{r:?}")).collect();
		let id = match &device.device {
			DeviceRef::Bluetooth { id, .. } => id.clone(),
			DeviceRef::Network { host, port, .. } => format!("{host}:{port}"),
		};
		println!("{id:<40} {:<28} {rssi:>8}  {}", device.device.name(), roles.join(", "));
	}
	Ok(())
}

fn ride(args: &[String]) -> Result<(), String> {
	let options = options(args)?;
	let engine = engine(options.iter().any(|(n, _)| n == "simulated"))?;
	let mut grade = 0.0;
	for (name, value) in &options {
		let bluetooth = || DeviceRef::Bluetooth {
			id: value.clone(),
			name: String::new(),
		};
		match name.as_str() {
			"simulated" => {}
			"trainer" => engine.connect(Role::Trainer, bluetooth()),
			"power" => engine.connect(Role::PowerMeter, bluetooth()),
			"heart" => engine.connect(Role::HeartRate, bluetooth()),
			"controller" => engine.connect(Role::Controller, bluetooth()),
			"controller-tcp" => {
				let (host, port) = value.rsplit_once(':').ok_or("--controller-tcp needs HOST:PORT")?;
				let port = port.parse().map_err(|_| "--controller-tcp needs a numeric port")?;
				engine.connect(
					Role::Controller,
					DeviceRef::Network {
						key: format!("tcp:{value}"),
						name: value.clone(),
						host: host.into(),
						port,
					},
				);
			}
			"grade" => grade = value.parse().map_err(|_| "--grade needs a number")?,
			_ => return Err(format!("unknown option --{name}\n\n{USAGE}")),
		}
	}
	let (lines, input) = mpsc::channel();
	std::thread::spawn(move || {
		for line in std::io::stdin().lock().lines().map_while(Result::ok) {
			if lines.send(line).is_err() {
				return;
			}
		}
	});
	let mut last_status = Instant::now();
	loop {
		while let Ok(line) = input.try_recv() {
			match line.trim().split_once(' ').unwrap_or((line.trim(), "")) {
				("+", _) => engine.shift(1),
				("-", _) => engine.shift(-1),
				("g", value) => grade = value.trim().parse().unwrap_or(grade),
				("q", _) => return Ok(()),
				_ => eprintln!("commands: +, -, g PERCENT, q"),
			}
		}
		engine.set_ride(Some(Ride {
			gradient: grade / 100.0,
			rolling_resistance: 0.004,
			slope_scale: 1.0,
			mass_kg: 85.0,
			drag_area_m2: 0.0,
		}));
		while let Some(event) = engine.poll_event() {
			print_event(&event);
		}
		if last_status.elapsed() >= Duration::from_secs(1) {
			last_status = Instant::now();
			print_status(&engine.snapshot(), grade);
		}
		std::thread::sleep(Duration::from_millis(50));
	}
}

fn print_event(event: &Event) {
	match event {
		Event::Role {
			role,
			state,
			device,
			error,
			..
		} => {
			let name = device.as_ref().map(|d| d.name().to_owned()).unwrap_or_default();
			let error = error.map(|e| format!(" ({e:?})")).unwrap_or_default();
			println!("{role:?} {name} {state:?}{error}");
		}
		Event::Gear { gear, ratio, .. } => println!("gear {gear} (ratio {ratio:.2})"),
		Event::Press { button } => println!("button 0x{button:02X}"),
		Event::Pairing { device, active } => println!(
			"pairing {device}: {}",
			if *active { "confirm on the system prompt" } else { "done" }
		),
		Event::Bluetooth { available, reason } => println!(
			"Bluetooth {}",
			if *available {
				"ready".to_owned()
			} else {
				format!("unavailable: {reason}")
			}
		),
	}
}

fn print_status(s: &Snapshot, grade: f64) {
	let value = |v: f64, unit: &str| if v.is_nan() { "-".to_owned() } else { format!("{v:.0} {unit}") };
	println!(
		"road {grade:.1} %  trainer asked {:.2} % acked {:.2} %  gear {} ({:.2})  {}  {}  {}  {}  steer {:+.2} brake {:.2}",
		s.requested_grade_percent,
		s.acknowledged_grade_percent,
		s.gear,
		s.gear_ratio,
		value(s.power_watts, "W"),
		value(s.cadence_rpm, "rpm"),
		value(s.speed_kmh, "km/h"),
		value(s.heart_rate_bpm, "bpm"),
		s.steering,
		s.brake
	);
}
