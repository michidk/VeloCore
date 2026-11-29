//! Simulated devices: a smart trainer that answers its control point, a heart rate strap, a power meter and an
//! OpenBikeControl controller. Used by the tests and to try a game without hardware.

use super::execution::Shared as Arc;
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use uuid::Uuid;

use super::transport::{Advertisement, BoxFut, Error, ErrorKind, EventSender, Transport, TransportEvent};
use crate::{ftms, obc, sensors};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeKind {
	/// FTMS with simulation support; also relays a heart rate in its bike data.
	Trainer,
	HeartRate,
	PowerMeter,
	Controller,
}

impl FakeKind {
	fn services(self) -> Vec<Uuid> {
		match self {
			FakeKind::Trainer => vec![ftms::SERVICE, sensors::CYCLING_POWER_SERVICE],
			FakeKind::HeartRate => vec![sensors::HEART_RATE_SERVICE],
			FakeKind::PowerMeter => vec![sensors::CYCLING_POWER_SERVICE],
			FakeKind::Controller => vec![obc::BLE_SERVICE],
		}
	}
}

/// What the simulated world looks like, and what the engine did to it. Tests read and change it through
/// [`FakeTransport::state`].
#[derive(Debug)]
pub struct FakeState {
	pub devices: Vec<(String, String, FakeKind)>,
	pub connected: HashSet<String>,
	pub connect_attempts: Vec<String>,
	pub subscriptions: HashSet<(String, Uuid)>,
	pub control_writes: Vec<Vec<u8>>,
	pub scanning: bool,
	/// Whether the trainer answers control point writes.
	pub trainer_answers: bool,
	pub simulation_supported: bool,
	pub power_supported: bool,
	pub target_power: i16,
	/// The grade of the last simulation command the trainer accepted.
	pub grade_percent: f64,
	pub cadence_rpm: f64,
	pub heart_rate: u8,
	/// Devices that fail to connect with this error text.
	pub refuse: Option<String>,
}

#[derive(Clone)]
pub struct FakeTransport {
	pub state: Arc<Mutex<FakeState>>,
	events: EventSender,
}

impl FakeTransport {
	/// One device of every kind: "trainer", "strap", "pedals" and "controller".
	pub fn new(events: EventSender) -> Self {
		let devices = [
			("trainer", "Simulated trainer", FakeKind::Trainer),
			("strap", "Simulated strap", FakeKind::HeartRate),
			("pedals", "Simulated pedals", FakeKind::PowerMeter),
			("controller", "Simulated controller", FakeKind::Controller),
		];
		let state = FakeState {
			devices: devices
				.iter()
				.map(|(id, name, kind)| (id.to_string(), name.to_string(), *kind))
				.collect(),
			connected: HashSet::new(),
			connect_attempts: Vec::new(),
			subscriptions: HashSet::new(),
			control_writes: Vec::new(),
			scanning: false,
			trainer_answers: true,
			simulation_supported: true,
			power_supported: true,
			target_power: 0,
			grade_percent: 0.0,
			cadence_rpm: 90.0,
			heart_rate: 72,
			refuse: None,
		};
		FakeTransport {
			state: Arc::new(Mutex::new(state)),
			events,
		}
	}

	fn kind(&self, id: &str) -> Option<FakeKind> {
		self.state.lock().unwrap().devices.iter().find(|d| d.0 == id).map(|d| d.2)
	}

	/// Drops a connected device as if it went out of range.
	pub fn drop_link(&self, id: &str) {
		let mut s = self.state.lock().unwrap();
		if s.connected.remove(id) {
			s.subscriptions.retain(|(device, _)| device != id);
			let _ = self.events.send(TransportEvent::Disconnected(id.to_owned()));
		}
	}

	pub fn advertise(&self) {
		let s = self.state.lock().unwrap();
		for (id, name, kind) in &s.devices {
			let ad = Advertisement {
				id: id.clone(),
				name: name.clone(),
				rssi: -50,
				services: kind.services(),
			};
			let _ = self.events.send(TransportEvent::Device(ad));
		}
	}

	pub fn press(&self, button: u8, state: u8) {
		self.notify("controller", obc::BLE_BUTTON_STATE, vec![obc::MSG_BUTTON_STATE, button, state]);
	}

	fn notify(&self, device: &str, characteristic: Uuid, value: Vec<u8>) {
		if self
			.state
			.lock()
			.unwrap()
			.subscriptions
			.contains(&(device.to_owned(), characteristic))
		{
			let _ = self.events.send(TransportEvent::Notification {
				device: device.to_owned(),
				characteristic,
				value,
			});
		}
	}

	/// Sends one round of sensor data from every subscribed device, as real devices do about once a second.
	fn pulse(&self) {
		let (cadence, heart, grade) = {
			let s = self.state.lock().unwrap();
			(s.cadence_rpm, s.heart_rate, s.grade_percent)
		};
		// A crude rider: 90 rpm makes 30 km/h on the flat; a climb costs power.
		let speed = (cadence / 3.0).max(0.0);
		let power = (if cadence > 0.0 { 120.0 + grade * 25.0 } else { 0.0 }).max(0.0) as i16;
		let mut bike = vec![0x44, 0x02];
		bike.extend(((speed * 100.0) as u16).to_le_bytes());
		bike.extend(((cadence * 2.0) as u16).to_le_bytes());
		bike.extend(power.to_le_bytes());
		bike.push(heart.saturating_add(10));
		self.notify("trainer", ftms::INDOOR_BIKE_DATA, bike);
		self.notify("strap", sensors::HEART_RATE_MEASUREMENT, vec![0, heart]);
		let mut cps = vec![0, 0];
		cps.extend((power + 5).to_le_bytes());
		self.notify("pedals", sensors::CYCLING_POWER_MEASUREMENT, cps.clone());
		// Smart trainers usually offer the Cycling Power Service as well.
		self.notify("trainer", sensors::CYCLING_POWER_MEASUREMENT, cps);
	}
}

fn ready<T: Send + 'static>(value: Result<T, Error>) -> BoxFut<T> {
	Box::pin(async move { value })
}

impl Transport for FakeTransport {
	fn open(&self) -> BoxFut<String> {
		let pulse = self.clone();
		super::execution::spawn(async move {
			let mut every = super::execution::interval(Duration::from_millis(500));
			loop {
				every.tick().await;
				if pulse.state.lock().unwrap().scanning {
					pulse.advertise();
				}
				pulse.pulse();
				if pulse.events.is_closed() {
					return;
				}
			}
		});
		ready(Ok("Simulated adapter".into()))
	}

	fn start_scan(&self) -> BoxFut<()> {
		self.state.lock().unwrap().scanning = true;
		self.advertise();
		ready(Ok(()))
	}

	fn stop_scan(&self) -> BoxFut<()> {
		self.state.lock().unwrap().scanning = false;
		ready(Ok(()))
	}

	fn connect(&self, id: &str) -> BoxFut<Vec<Uuid>> {
		let kind = self.kind(id);
		let mut s = self.state.lock().unwrap();
		s.connect_attempts.push(id.to_owned());
		let result = match (kind, s.refuse.clone()) {
			(_, Some(error)) => Err(Error::platform(error)),
			(None, _) => Err(Error::new(ErrorKind::Failed, format!("No device {id}"))),
			(Some(kind), None) => {
				s.connected.insert(id.to_owned());
				Ok(kind.services())
			}
		};
		ready(result)
	}

	fn refresh_services(&self, id: &str) -> BoxFut<Vec<Uuid>> {
		ready(
			self.kind(id)
				.map(FakeKind::services)
				.ok_or_else(|| Error::new(ErrorKind::Failed, "unknown device")),
		)
	}

	fn disconnect(&self, id: &str) -> BoxFut<()> {
		let mut s = self.state.lock().unwrap();
		s.connected.remove(id);
		s.subscriptions.retain(|(device, _)| device != id);
		ready(Ok(()))
	}

	fn read(&self, id: &str, _service: Uuid, characteristic: Uuid) -> BoxFut<Vec<u8>> {
		let value = match (self.kind(id), characteristic) {
			// Target setting feature bit 13: simulation parameters supported.
			(Some(FakeKind::Trainer), ftms::FEATURE) => {
				let s = self.state.lock().unwrap();
				Ok(vec![
					0,
					0,
					0,
					0,
					if s.power_supported { 8 } else { 0 },
					if s.simulation_supported { 0x20 } else { 0 },
					0,
					0,
				])
			}
			(Some(FakeKind::Trainer), ftms::SUPPORTED_POWER_RANGE) => Ok(vec![0, 0, 0xD0, 0x07, 1, 0]),
			_ => Err(Error::new(ErrorKind::Failed, "Characteristic not found")),
		};
		ready(value)
	}

	fn write(&self, id: &str, _service: Uuid, characteristic: Uuid, data: Vec<u8>, _with_response: bool) -> BoxFut<()> {
		if characteristic == ftms::CONTROL_POINT && self.kind(id) == Some(FakeKind::Trainer) {
			let answers = {
				let mut s = self.state.lock().unwrap();
				s.control_writes.push(data.clone());
				if let Ok(sim) = <[u8; 7]>::try_from(data.as_slice()) {
					s.grade_percent = ftms::decode_simulation(&sim).grade_percent;
				}
				if data.first() == Some(&ftms::OP_SET_POWER) && data.len() == 3 {
					s.target_power = i16::from_le_bytes([data[1], data[2]]);
				}
				s.trainer_answers
			};
			if answers && let Some(&op) = data.first() {
				let me = self.clone();
				let id = id.to_owned();
				super::execution::spawn(
					async move { me.notify(&id, ftms::CONTROL_POINT, vec![ftms::OP_RESPONSE, op, ftms::RESULT_SUCCESS]) },
				);
			}
		}
		ready(Ok(()))
	}

	fn subscribe(&self, id: &str, service: Uuid, characteristic: Uuid) -> BoxFut<()> {
		let kind = self.kind(id);
		let mut s = self.state.lock().unwrap();
		let offered = kind.is_some_and(|k| k.services().contains(&service)) && s.connected.contains(id);
		if offered {
			s.subscriptions.insert((id.to_owned(), characteristic));
		}
		ready(if offered {
			Ok(())
		} else {
			Err(Error::new(ErrorKind::Failed, "Characteristic not found"))
		})
	}
}
