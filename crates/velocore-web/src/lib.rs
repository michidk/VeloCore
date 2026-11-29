//! Web Bluetooth adapter and JavaScript bindings for the shared VeloCore engine.
#![cfg(target_arch = "wasm32")]

mod transport;

use js_sys::{Function, Promise};
use std::cell::Cell;
use std::rc::Rc;
use tokio::sync::mpsc::unbounded_channel;
pub use transport::WebTransport;
use transport::js_error;
use velocore::{ConnectionState, DeviceRef, GearConfig, Handle, Ride, Role, Settings};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, future_to_promise};

fn serialize<T: serde::Serialize>(value: &T) -> Result<JsValue, JsValue> {
	serde_wasm_bindgen::to_value(value).map_err(|e| js_sys::Error::new(&e.to_string()).into())
}
fn role(value: u8) -> Result<Role, JsValue> {
	Role::from_u8(value).ok_or_else(|| js_sys::Error::new("Role must be 0 trainer, 1 power meter, 2 heart rate or 3 controller").into())
}
fn closed() -> JsValue {
	js_error(velocore::Error::new(velocore::ErrorKind::Closed, "VeloCore has been disposed"))
}

/// Inspect browser capabilities before displaying connection controls.
#[wasm_bindgen]
pub fn capabilities() -> JsValue {
	transport::support()
}

/// Browser host for the same actor, virtual drivetrain and control logic used by native games.
#[wasm_bindgen(js_name = VeloCore)]
pub struct BrowserTrainer {
	handle: Handle,
	transport: WebTransport,
	disposed: Rc<Cell<bool>>,
	revisions: Rc<Cell<[u64; 4]>>,
	settings: Cell<Settings>,
	simulated: bool,
	disposal: Option<Promise>,
	visibility: Option<(Closure<dyn FnMut()>, Function)>,
}

#[wasm_bindgen(js_class = VeloCore)]
impl BrowserTrainer {
	/// Pass true for simulated devices. No native runtime or Bluetooth permission is required for simulation.
	#[wasm_bindgen(constructor)]
	pub fn new(simulated: bool) -> Self {
		let (tx, rx) = unbounded_channel();
		let transport = WebTransport::new(tx.clone());
		let backend: Rc<dyn velocore::transport::Transport> = if simulated {
			Rc::new(velocore::fake::FakeTransport::new(tx))
		} else {
			Rc::new(transport.clone())
		};
		let handle = velocore::start(backend, rx);
		let pause_handle = handle.clone();
		let callback = Closure::new(move || pause_handle.pause());
		let detach = transport::watch_visibility(callback.as_ref().unchecked_ref());
		Self {
			handle,
			transport,
			disposed: Rc::new(Cell::new(false)),
			revisions: Default::default(),
			settings: Cell::new(Settings::default()),
			simulated,
			disposal: None,
			visibility: Some((callback, detach)),
		}
	}

	/// Call directly from a click handler. Resolves to a DeviceRef after the browser chooser grants access.
	#[wasm_bindgen(js_name = requestDevice)]
	pub fn request_device(&self, value: u8) -> Result<Promise, JsValue> {
		self.ensure_open()?;
		let role = role(value)?;
		if self.simulated {
			return Err(js_sys::Error::new("Use devices() to select a simulated device").into());
		}
		let service = match role {
			Role::Trainer => velocore::ftms::SERVICE,
			Role::PowerMeter => velocore::sensors::CYCLING_POWER_SERVICE,
			Role::HeartRate => velocore::sensors::HEART_RATE_SERVICE,
			Role::Controller => velocore::obc::BLE_SERVICE,
		};
		let services = serialize(&transport::permitted_services())?;
		// Invoke now, before future_to_promise schedules any asynchronous Rust work.
		let promise = transport::request_device(&service.to_string(), &services).map_err(transport::chooser_error)?;
		let transport = self.transport.clone();
		let disposed = self.disposed.clone();
		Ok(future_to_promise(async move {
			let device = JsFuture::from(promise).await.map_err(transport::chooser_error)?;
			if disposed.get() {
				return Err(closed());
			}
			serialize(&transport.register(device, Some(service)).map_err(js_error)?)
		}))
	}

	/// Restores only existing browser permissions; never opens a chooser.
	#[wasm_bindgen(js_name = restoreDevices)]
	pub fn restore_devices(&self) -> Result<Promise, JsValue> {
		self.ensure_open()?;
		let promise = transport::granted_devices().map_err(|e| js_error(transport::error(e)))?;
		let transport = self.transport.clone();
		let disposed = self.disposed.clone();
		Ok(future_to_promise(async move {
			let devices = JsFuture::from(promise).await.map_err(|e| js_error(transport::error(e)))?;
			if disposed.get() {
				return Err(closed());
			}
			let mut registered = Vec::new();
			for device in js_sys::Array::from(&devices).iter() {
				registered.push(transport.register(device, None).map_err(js_error)?);
			}
			serialize(&registered)
		}))
	}

	/// Resolves after the selected role connects and subscribes, or rejects with an engine error code.
	pub fn connect(&self, value: u8, device: JsValue) -> Result<Promise, JsValue> {
		self.ensure_open()?;
		let role = role(value)?;
		let device: DeviceRef = serde_wasm_bindgen::from_value(device).map_err(|e| js_sys::Error::new(&e.to_string()))?;
		if matches!(device, DeviceRef::Network { .. }) {
			return Err(js_error(velocore::Error::new(
				velocore::ErrorKind::Unsupported,
				"Raw TCP and mDNS are unavailable in a browser; use OpenBikeControl over BLE",
			)));
		}
		if !self.simulated
			&& let DeviceRef::Bluetooth { id, .. } = &device
		{
			self.transport.require_permission(id).map_err(js_error)?;
		}
		let revision = self.bump(role);
		self.handle.connect(role, device);
		Ok(wait_role(
			self.handle.clone(),
			role,
			true,
			self.revisions.clone(),
			revision,
			self.disposed.clone(),
		))
	}

	/// Resolves after the role releases its connection. Other roles can keep the physical device connected.
	pub fn disconnect(&self, value: u8) -> Result<Promise, JsValue> {
		self.ensure_open()?;
		let role = role(value)?;
		let revision = self.bump(role);
		self.handle.disconnect(role);
		Ok(wait_role(
			self.handle.clone(),
			role,
			false,
			self.revisions.clone(),
			revision,
			self.disposed.clone(),
		))
	}

	pub fn devices(&self) -> Result<JsValue, JsValue> {
		self.ensure_open()?;
		self.handle.scan(std::time::Duration::from_secs(1));
		serialize(&self.handle.devices())
	}
	pub fn snapshot(&self) -> Result<JsValue, JsValue> {
		self.ensure_open()?;
		serialize(&self.handle.snapshot())
	}
	pub fn diagnostics(&self) -> Result<JsValue, JsValue> {
		self.ensure_open()?;
		serialize(&self.handle.diagnostics())
	}
	#[wasm_bindgen(js_name = pollEvent)]
	pub fn poll_event(&self) -> Result<JsValue, JsValue> {
		self.ensure_open()?;
		serialize(&self.handle.poll_event())
	}

	#[wasm_bindgen(js_name = setSettings)]
	pub fn set_settings(&self, value: JsValue) -> Result<(), JsValue> {
		self.ensure_open()?;
		let settings: Settings = serde_wasm_bindgen::from_value(value).map_err(|e| js_sys::Error::new(&e.to_string()))?;
		self.settings.set(settings);
		self.handle.set_settings(settings);
		Ok(())
	}
	#[wasm_bindgen(js_name = setMode)]
	pub fn set_mode(&self, mode: &str) -> Result<(), JsValue> {
		self.ensure_open()?;
		let mut settings = self.settings.get();
		settings.control_mode = match mode {
			"sim" => velocore::ControlMode::Sim,
			"erg" => velocore::ControlMode::Erg,
			_ => return Err(js_sys::Error::new("Mode must be sim or erg").into()),
		};
		self.settings.set(settings);
		self.handle.set_settings(settings);
		Ok(())
	}
	#[wasm_bindgen(js_name = setGears)]
	pub fn set_gears(&self, ratios: Vec<f64>, starting_gear: i32) -> Result<(), JsValue> {
		self.ensure_open()?;
		self.handle
			.set_gears(GearConfig::new(ratios, starting_gear).map_err(|e| js_sys::Error::new(&e.to_string()))?);
		Ok(())
	}
	#[wasm_bindgen(js_name = setRide)]
	pub fn set_ride(&self, value: JsValue) -> Result<(), JsValue> {
		self.ensure_open()?;
		let ride: Option<Ride> = serde_wasm_bindgen::from_value(value).map_err(|e| js_sys::Error::new(&e.to_string()))?;
		if ride.is_some_and(|r| {
			![r.gradient, r.rolling_resistance, r.slope_scale, r.mass_kg, r.drag_area_m2]
				.iter()
				.all(|v| v.is_finite())
				|| r.mass_kg <= 0.0
				|| r.rolling_resistance < 0.0
				|| r.drag_area_m2 < 0.0
		}) {
			return Err(
				js_sys::Error::new("Ride values must be finite, with positive mass and nonnegative rolling resistance and drag").into(),
			);
		}
		self.handle.set_ride(ride);
		Ok(())
	}
	#[wasm_bindgen(js_name = setWorkoutPower)]
	pub fn set_workout_power(&self, watts: Option<f64>) -> Result<(), JsValue> {
		self.ensure_open()?;
		self.handle.set_workout_power(watts).map_err(|e| js_sys::Error::new(e).into())
	}
	pub fn shift(&self, delta: i32) -> Result<(), JsValue> {
		self.ensure_open()?;
		self.handle.shift(delta);
		Ok(())
	}
	pub fn pause(&self) -> Result<(), JsValue> {
		self.ensure_open()?;
		self.handle.pause();
		Ok(())
	}
	#[wasm_bindgen(js_name = setApp)]
	pub fn set_app(&self, id: &str, version: &str) -> Result<(), JsValue> {
		self.ensure_open()?;
		self.handle.set_app(id, version);
		Ok(())
	}

	/// Await this before freeing the Wasm object. Final unload delivery is never guaranteed by browsers.
	pub fn dispose(&mut self) -> Promise {
		if let Some(promise) = &self.disposal {
			return promise.clone();
		}
		self.disposed.set(true);
		self.detach_visibility();
		let handle = self.handle.clone();
		let transport = self.transport.clone();
		let promise = future_to_promise(async move {
			handle.shutdown().await;
			transport.dispose();
			Ok(JsValue::UNDEFINED)
		});
		self.disposal = Some(promise.clone());
		promise
	}
}

impl BrowserTrainer {
	/// Typed Rust access for Wasm games that do not need JavaScript serialization. Invalid after disposal.
	pub fn handle(&self) -> &Handle {
		&self.handle
	}

	fn ensure_open(&self) -> Result<(), JsValue> {
		if self.disposed.get() { Err(closed()) } else { Ok(()) }
	}
	fn bump(&self, role: Role) -> u64 {
		let mut revisions = self.revisions.get();
		revisions[role as usize] += 1;
		self.revisions.set(revisions);
		revisions[role as usize]
	}
	fn detach_visibility(&mut self) {
		if let Some((_callback, detach)) = self.visibility.take() {
			let _ = detach.call0(&JsValue::UNDEFINED);
		}
	}
}
impl Drop for BrowserTrainer {
	fn drop(&mut self) {
		self.detach_visibility();
		if !self.disposed.replace(true) {
			let handle = self.handle.clone();
			let transport = self.transport.clone();
			wasm_bindgen_futures::spawn_local(async move {
				handle.shutdown().await;
				transport.dispose();
			});
		}
	}
}

fn wait_role(handle: Handle, role: Role, connect: bool, revisions: Rc<Cell<[u64; 4]>>, revision: u64, disposed: Rc<Cell<bool>>) -> Promise {
	future_to_promise(async move {
		for _ in 0..1800 {
			transport::delay(50).await;
			if disposed.get() {
				return Err(closed());
			}
			if revisions.get()[role as usize] != revision {
				return Err(js_error(velocore::Error::new(
					velocore::ErrorKind::Cancelled,
					"A newer connection operation replaced this one",
				)));
			}
			let status = handle.snapshot().role(role);
			if status.state
				== if connect {
					ConnectionState::Connected as u8
				} else {
					ConnectionState::Disconnected as u8
				} {
				return Ok(JsValue::UNDEFINED);
			}
			if connect && status.state == ConnectionState::Disconnected as u8 && status.error != 0 {
				let error = js_sys::Error::new("Device connection failed; inspect role events for details");
				let _ = js_sys::Reflect::set(&error, &"code".into(), &status.error.into());
				return Err(error.into());
			}
		}
		handle.disconnect(role);
		Err(js_error(velocore::Error::new(
			velocore::ErrorKind::NoAnswer,
			"Device operation timed out",
		)))
	})
}
