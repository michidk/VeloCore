use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use js_sys::{Function, Promise, Reflect, Uint8Array};
use uuid::Uuid;
use velocore::transport::{Advertisement, BoxFut, Error, ErrorKind, EventSender, Transport, TransportEvent};
use velocore::{ftms, obc, sensors};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/bluetooth.js")]
extern "C" {
	#[wasm_bindgen(js_name = support)]
	pub fn support() -> JsValue;
	#[wasm_bindgen(catch, js_name = requestDevice)]
	pub fn request_device(service: &str, services: &JsValue) -> Result<Promise, JsValue>;
	#[wasm_bindgen(catch, js_name = grantedDevices)]
	pub fn granted_devices() -> Result<Promise, JsValue>;
	#[wasm_bindgen(js_name = deviceInfo)]
	fn device_info(device: &JsValue) -> JsValue;
	#[wasm_bindgen(js_name = createSession)]
	fn create_session(device: &JsValue, emit: &Function) -> JsValue;
	#[wasm_bindgen(catch, js_name = connect)]
	async fn connect_session(session: &JsValue) -> Result<JsValue, JsValue>;
	#[wasm_bindgen(catch, js_name = services)]
	async fn services_session(session: &JsValue) -> Result<JsValue, JsValue>;
	#[wasm_bindgen(catch, js_name = read)]
	async fn read_session(session: &JsValue, service: &str, characteristic: &str) -> Result<JsValue, JsValue>;
	#[wasm_bindgen(catch, js_name = write)]
	async fn write_session(session: &JsValue, service: &str, characteristic: &str, bytes: &[u8], response: bool) -> Result<(), JsValue>;
	#[wasm_bindgen(catch, js_name = subscribe)]
	async fn subscribe_session(session: &JsValue, service: &str, characteristic: &str) -> Result<(), JsValue>;
	#[wasm_bindgen(catch, js_name = disconnect)]
	fn disconnect_session(session: &JsValue) -> Result<(), JsValue>;
	#[wasm_bindgen(js_name = dispose)]
	fn dispose_session(session: &JsValue);
	#[wasm_bindgen(js_name = watchVisibility)]
	pub fn watch_visibility(pause: &Function) -> Function;
	pub async fn delay(ms: u32);
}

pub fn property(value: &JsValue, name: &str) -> String {
	Reflect::get(value, &JsValue::from_str(name))
		.ok()
		.and_then(|v| v.as_string())
		.unwrap_or_default()
}

pub fn error(value: JsValue) -> Error {
	let name = property(&value, "name");
	let code = property(&value, "code");
	let kind = match (code.as_str(), name.as_str()) {
		("unavailable", _) => ErrorKind::Unavailable,
		("unsupported", _) => ErrorKind::Unsupported,
		("closed", _) => ErrorKind::Closed,
		("timeout", _) => ErrorKind::NoAnswer,
		(_, "NotFoundError") => ErrorKind::MissingService,
		(_, "SecurityError" | "NotAllowedError") => ErrorKind::PermissionDenied,
		(_, "NetworkError") => ErrorKind::Lost,
		(_, "NotSupportedError") => ErrorKind::Unsupported,
		_ => ErrorKind::Failed,
	};
	let detail = property(&value, "message");
	Error::new(kind, if detail.is_empty() { format!("{value:?}") } else { detail })
}

pub fn chooser_error(value: JsValue) -> JsValue {
	let mut result = error(value.clone());
	if property(&value, "name") == "NotFoundError" {
		result.kind = ErrorKind::Cancelled;
	}
	js_error(result)
}

pub fn js_error(error: Error) -> JsValue {
	let value = js_sys::Error::new(&error.detail);
	let _ = Reflect::set(&value, &"code".into(), &(error.kind as i32).into());
	value.into()
}

pub fn permitted_services() -> Vec<String> {
	[
		ftms::SERVICE,
		sensors::HEART_RATE_SERVICE,
		sensors::CYCLING_POWER_SERVICE,
		obc::BLE_SERVICE,
	]
	.map(|id| id.to_string())
	.to_vec()
}

fn parse_services(value: JsValue) -> Result<Vec<Uuid>, Error> {
	let strings: Vec<String> = serde_wasm_bindgen::from_value(value).map_err(|e| Error::new(ErrorKind::DiscoveryFailed, e.to_string()))?;
	strings
		.into_iter()
		.map(|s| Uuid::parse_str(&s).map_err(|e| Error::new(ErrorKind::DiscoveryFailed, e.to_string())))
		.collect()
}

struct Device {
	id: String,
	name: String,
	services: RefCell<Vec<Uuid>>,
	session: JsValue,
	// JavaScript holds the function, so retain its Rust allocation through listener teardown.
	_callback: Closure<dyn FnMut(String, String, Uint8Array)>,
}
impl Drop for Device {
	fn drop(&mut self) {
		dispose_session(&self.session);
	}
}

/// Web Bluetooth device registry and GATT adapter for the shared engine.
#[derive(Clone)]
pub struct WebTransport {
	devices: Rc<RefCell<BTreeMap<String, Rc<Device>>>>,
	events: EventSender,
}

impl WebTransport {
	pub fn new(events: EventSender) -> Self {
		Self {
			devices: Default::default(),
			events,
		}
	}

	pub fn register(&self, device: JsValue, service: Option<Uuid>) -> Result<velocore::DeviceRef, Error> {
		let info = device_info(&device);
		let id = property(&info, "id");
		let name = property(&info, "name");
		if id.is_empty() {
			return Err(Error::new(ErrorKind::DiscoveryFailed, "Device has no browser identifier"));
		}
		if !self.devices.borrow().contains_key(&id) {
			let device_id = id.clone();
			let events = self.events.clone();
			let callback = Closure::new(move |kind: String, characteristic: String, value: Uint8Array| {
				let event = if kind == "disconnected" {
					TransportEvent::Disconnected(device_id.clone())
				} else if let Ok(characteristic) = Uuid::parse_str(&characteristic) {
					TransportEvent::Notification {
						device: device_id.clone(),
						characteristic,
						value: value.to_vec(),
					}
				} else {
					return;
				};
				let _ = events.send(event);
			});
			let session = create_session(&device, callback.as_ref().unchecked_ref());
			self.devices.borrow_mut().insert(
				id.clone(),
				Rc::new(Device {
					id: id.clone(),
					name: name.clone(),
					services: RefCell::new(service.into_iter().collect()),
					session,
					_callback: callback,
				}),
			);
		}
		if let Some(service) = service {
			let devices = self.devices.borrow();
			let mut known = devices[&id].services.borrow_mut();
			if !known.contains(&service) {
				known.push(service);
			}
		}
		self.advertise();
		Ok(velocore::DeviceRef::Bluetooth { id, name })
	}

	pub fn require_permission(&self, id: &str) -> Result<(), Error> {
		self.get(id).map(|_| ())
	}

	fn get(&self, id: &str) -> Result<Rc<Device>, Error> {
		self.devices.borrow().get(id).cloned().ok_or_else(|| {
			Error::new(
				ErrorKind::PermissionDenied,
				"Select this device with the browser chooser, or restore previously authorized devices first",
			)
		})
	}

	fn advertise(&self) {
		for device in self.devices.borrow().values() {
			let _ = self.events.send(TransportEvent::Device(Advertisement {
				id: device.id.clone(),
				name: device.name.clone(),
				rssi: 0,
				// These are permitted services; connection discovery validates what the device actually offers.
				services: device.services.borrow().clone(),
			}));
		}
	}

	pub fn dispose(&self) {
		for device in self.devices.borrow().values() {
			dispose_session(&device.session);
		}
		self.devices.borrow_mut().clear();
	}
}

impl Transport for WebTransport {
	fn open(&self) -> BoxFut<String> {
		let caps = support();
		Box::pin(async move {
			let enabled = |name: &str| Reflect::get(&caps, &name.into()).ok().and_then(|v| v.as_bool()).unwrap_or(false);
			if !enabled("secureContext") {
				Err(Error::new(ErrorKind::Unavailable, "Web Bluetooth requires HTTPS or localhost"))
			} else if !enabled("bluetooth") {
				Err(Error::new(ErrorKind::Unavailable, "Web Bluetooth is unavailable in this browser"))
			} else {
				Ok("Web Bluetooth".into())
			}
		})
	}
	fn start_scan(&self) -> BoxFut<()> {
		self.advertise();
		Box::pin(async { Ok(()) })
	}
	fn stop_scan(&self) -> BoxFut<()> {
		Box::pin(async { Ok(()) })
	}
	fn connect(&self, id: &str) -> BoxFut<Vec<Uuid>> {
		let device = self.get(id);
		let events = self.events.clone();
		Box::pin(async move {
			let device = device?;
			let services = parse_services(connect_session(&device.session).await.map_err(error)?)?;
			*device.services.borrow_mut() = services.clone();
			let _ = events.send(TransportEvent::Device(Advertisement {
				id: device.id.clone(),
				name: device.name.clone(),
				rssi: 0,
				services: services.clone(),
			}));
			Ok(services)
		})
	}
	fn refresh_services(&self, id: &str) -> BoxFut<Vec<Uuid>> {
		let device = self.get(id);
		Box::pin(async move { parse_services(services_session(&device?.session).await.map_err(error)?) })
	}
	fn disconnect(&self, id: &str) -> BoxFut<()> {
		let device = self.get(id);
		Box::pin(async move { disconnect_session(&device?.session).map_err(error) })
	}
	fn read(&self, id: &str, service: Uuid, characteristic: Uuid) -> BoxFut<Vec<u8>> {
		let device = self.get(id);
		Box::pin(async move {
			Ok(Uint8Array::new(
				&read_session(&device?.session, &service.to_string(), &characteristic.to_string())
					.await
					.map_err(error)?,
			)
			.to_vec())
		})
	}
	fn write(&self, id: &str, service: Uuid, characteristic: Uuid, data: Vec<u8>, response: bool) -> BoxFut<()> {
		let device = self.get(id);
		Box::pin(async move {
			write_session(&device?.session, &service.to_string(), &characteristic.to_string(), &data, response)
				.await
				.map_err(error)
		})
	}
	fn subscribe(&self, id: &str, service: Uuid, characteristic: Uuid) -> BoxFut<()> {
		let device = self.get(id);
		Box::pin(async move {
			subscribe_session(&device?.session, &service.to_string(), &characteristic.to_string())
				.await
				.map_err(error)
		})
	}
}
