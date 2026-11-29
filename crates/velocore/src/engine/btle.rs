//! The platform Bluetooth stack (WinRT on Windows, BlueZ on Linux, CoreBluetooth on macOS) through btleplug.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use btleplug::api::{Central, CentralEvent, CentralState, Characteristic, Manager as _, Peripheral as _, ScanFilter, WriteType};
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
use futures::StreamExt;
use uuid::Uuid;

use super::transport::{Advertisement, BoxFut, Error, ErrorKind, EventSender, Transport, TransportEvent};

/// How long a connection attempt may take before it is given up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub struct BtleTransport {
	inner: Arc<Inner>,
}

struct Inner {
	events: EventSender,
	adapter: Mutex<Option<Adapter>>,
	/// Peripherals seen by a scan, by the id handed to the engine.
	peripherals: Mutex<HashMap<String, Peripheral>>,
	/// Devices whose notification stream is already forwarded; the stream outlives single connections.
	forwarding: Mutex<HashSet<String>>,
}

impl BtleTransport {
	pub fn new(events: EventSender) -> Self {
		BtleTransport {
			inner: Arc::new(Inner {
				events,
				adapter: Mutex::default(),
				peripherals: Mutex::default(),
				forwarding: Mutex::default(),
			}),
		}
	}
}

fn failed(error: impl ToString) -> Error {
	Error::platform(error.to_string())
}

impl Inner {
	fn emit(&self, event: TransportEvent) {
		let _ = self.events.send(event);
	}

	fn adapter(&self) -> Result<Adapter, Error> {
		self.adapter
			.lock()
			.unwrap()
			.clone()
			.ok_or_else(|| Error::new(ErrorKind::Unavailable, "No Bluetooth adapter"))
	}

	fn peripheral(&self, id: &str) -> Result<Peripheral, Error> {
		self.peripherals
			.lock()
			.unwrap()
			.get(id)
			.cloned()
			.ok_or_else(|| Error::new(ErrorKind::NotFound, format!("Device {id} has not been seen by a scan")))
	}

	async fn report_device(&self, adapter: &Adapter, id: &PeripheralId) {
		let Ok(peripheral) = adapter.peripheral(id).await else { return };
		let Ok(Some(properties)) = peripheral.properties().await else {
			return;
		};
		let key = id.to_string();
		self.peripherals.lock().unwrap().insert(key.clone(), peripheral);
		self.emit(TransportEvent::Device(Advertisement {
			id: key,
			name: properties.local_name.or(properties.advertisement_name).unwrap_or_default(),
			rssi: properties.rssi.unwrap_or(i16::MIN),
			services: properties.services,
		}));
	}

	/// Windows does not start pairing when a secured GATT attribute rejects access. Pair once and retry.
	async fn authenticated<T, F, Fut>(&self, peripheral: &Peripheral, mut operation: F) -> Result<T, Error>
	where
		F: FnMut() -> Fut,
		Fut: Future<Output = Result<T, Error>>,
	{
		let result = operation().await;
		#[cfg(target_os = "windows")]
		if result.as_ref().err().is_some_and(|error| requires_authentication(&error.detail)) {
			let device = peripheral.id().to_string();
			self.emit(TransportEvent::Pairing {
				device: device.clone(),
				active: true,
			});
			let paired = pair_windows(peripheral).await;
			self.emit(TransportEvent::Pairing { device, active: false });
			paired.map_err(Error::platform)?;
			return operation().await;
		}
		#[cfg(not(target_os = "windows"))]
		let _ = peripheral;
		result
	}
}

fn characteristic(peripheral: &Peripheral, service: Uuid, characteristic: Uuid) -> Result<Characteristic, Error> {
	let services = peripheral.services();
	let found = services
		.iter()
		.find(|s| s.uuid == service)
		.ok_or_else(|| Error::new(ErrorKind::MissingService, format!("Service {service} not found")))?;
	// Windows reports a service another program holds as present but empty.
	if found.characteristics.is_empty() {
		return Err(Error::new(
			ErrorKind::Failed,
			format!("Service {service} is not accessible (is another program connected to the device?)"),
		));
	}
	found
		.characteristics
		.iter()
		.find(|c| c.uuid == characteristic)
		.cloned()
		.ok_or_else(|| {
			Error::new(
				ErrorKind::Failed,
				format!("Characteristic {characteristic} of service {service} not found"),
			)
		})
}

fn service_uuids(peripheral: &Peripheral) -> Vec<Uuid> {
	peripheral.services().iter().map(|s| s.uuid).collect()
}

async fn forward_events(
	inner: Arc<Inner>,
	adapter: Adapter,
	mut events: std::pin::Pin<Box<dyn futures::Stream<Item = CentralEvent> + Send>>,
) {
	while let Some(event) = events.next().await {
		match event {
			CentralEvent::DeviceDiscovered(id)
			| CentralEvent::DeviceUpdated(id)
			| CentralEvent::ServicesAdvertisement { id, .. }
			| CentralEvent::RssiUpdate { id, .. } => inner.report_device(&adapter, &id).await,
			CentralEvent::DeviceDisconnected(id) => inner.emit(TransportEvent::Disconnected(id.to_string())),
			_ => {}
		}
	}
}

impl Transport for BtleTransport {
	fn open(&self) -> BoxFut<String> {
		let inner = self.inner.clone();
		Box::pin(async move {
			let unavailable = |e: btleplug::Error| Error::new(ErrorKind::Unavailable, e.to_string());
			let manager = Manager::new().await.map_err(unavailable)?;
			let adapter = manager
				.adapters()
				.await
				.map_err(unavailable)?
				.into_iter()
				.next()
				.ok_or_else(|| Error::new(ErrorKind::Unavailable, "no adapter found"))?;
			if adapter.adapter_state().await.ok() == Some(CentralState::PoweredOff) {
				return Err(Error::new(ErrorKind::Unavailable, "switched off"));
			}
			let info = adapter.adapter_info().await.unwrap_or_default();
			let events = adapter.events().await.map_err(unavailable)?;
			*inner.adapter.lock().unwrap() = Some(adapter.clone());
			tokio::spawn(forward_events(inner.clone(), adapter, events));
			Ok(info)
		})
	}

	fn start_scan(&self) -> BoxFut<()> {
		let inner = self.inner.clone();
		Box::pin(async move { inner.adapter()?.start_scan(ScanFilter::default()).await.map_err(failed) })
	}

	fn stop_scan(&self) -> BoxFut<()> {
		let inner = self.inner.clone();
		Box::pin(async move { inner.adapter()?.stop_scan().await.map_err(failed) })
	}

	fn connect(&self, id: &str) -> BoxFut<Vec<Uuid>> {
		let inner = self.inner.clone();
		let id = id.to_owned();
		Box::pin(async move {
			let peripheral = inner.peripheral(&id)?;
			let connected = inner
				.authenticated(&peripheral, || async {
					tokio::time::timeout(CONNECT_TIMEOUT, peripheral.connect())
						.await
						.map_err(|_| Error::new(ErrorKind::NoAnswer, "Connecting timed out"))?
						.map_err(failed)?;
					peripheral.discover_services().await.map_err(failed)?;
					// WinRT can complete discovery with an empty cache after a failed authentication attempt. Reopen
					// the connection instead of reporting a connected device with no services.
					if peripheral.services().is_empty() {
						peripheral.disconnect().await.map_err(failed)?;
						peripheral.connect().await.map_err(failed)?;
						peripheral.discover_services().await.map_err(failed)?;
					}
					if peripheral.services().is_empty() {
						return Err(Error::platform(
							"SERVICE_DISCOVERY_FAILED: The platform returned no Bluetooth services. Reconnect the device; if this persists, remove its system pairing and pair again.",
						));
					}
					Ok(())
				})
				.await;
			if let Err(error) = connected {
				let _ = peripheral.disconnect().await;
				return Err(error);
			}
			if inner.forwarding.lock().unwrap().insert(id.clone()) {
				match peripheral.notifications().await {
					Ok(mut stream) => {
						let inner = inner.clone();
						let id = id.clone();
						tokio::spawn(async move {
							while let Some(n) = stream.next().await {
								inner.emit(TransportEvent::Notification {
									device: id.clone(),
									characteristic: n.uuid,
									value: n.value,
								});
							}
							inner.forwarding.lock().unwrap().remove(&id);
						});
					}
					Err(e) => {
						inner.forwarding.lock().unwrap().remove(&id);
						let _ = peripheral.disconnect().await;
						return Err(Error::new(ErrorKind::Failed, format!("Notifications are unavailable: {e}")));
					}
				}
			}
			Ok(service_uuids(&peripheral))
		})
	}

	fn refresh_services(&self, id: &str) -> BoxFut<Vec<Uuid>> {
		let inner = self.inner.clone();
		let id = id.to_owned();
		Box::pin(async move {
			let peripheral = inner.peripheral(&id)?;
			inner
				.authenticated(&peripheral, || async { peripheral.discover_services().await.map_err(failed) })
				.await?;
			Ok(service_uuids(&peripheral))
		})
	}

	fn disconnect(&self, id: &str) -> BoxFut<()> {
		let inner = self.inner.clone();
		let id = id.to_owned();
		Box::pin(async move { inner.peripheral(&id)?.disconnect().await.map_err(failed) })
	}

	fn read(&self, id: &str, service: Uuid, characteristic_uuid: Uuid) -> BoxFut<Vec<u8>> {
		let inner = self.inner.clone();
		let id = id.to_owned();
		Box::pin(async move {
			let peripheral = inner.peripheral(&id)?;
			let c = characteristic(&peripheral, service, characteristic_uuid)?;
			peripheral.read(&c).await.map_err(failed)
		})
	}

	fn write(&self, id: &str, service: Uuid, characteristic_uuid: Uuid, data: Vec<u8>, with_response: bool) -> BoxFut<()> {
		let inner = self.inner.clone();
		let id = id.to_owned();
		Box::pin(async move {
			let peripheral = inner.peripheral(&id)?;
			let c = characteristic(&peripheral, service, characteristic_uuid)?;
			let kind = if with_response {
				WriteType::WithResponse
			} else {
				WriteType::WithoutResponse
			};
			peripheral.write(&c, &data, kind).await.map_err(failed)
		})
	}

	fn subscribe(&self, id: &str, service: Uuid, characteristic_uuid: Uuid) -> BoxFut<()> {
		let inner = self.inner.clone();
		let id = id.to_owned();
		Box::pin(async move {
			let peripheral = inner.peripheral(&id)?;
			inner
				.authenticated(&peripheral, || async {
					// Switching sources keeps the physical link alive, but Windows can still invalidate its service
					// cache, so refresh before treating a missing characteristic as final.
					if characteristic(&peripheral, service, characteristic_uuid).is_err() {
						peripheral.discover_services().await.map_err(failed)?;
					}
					let c = characteristic(&peripheral, service, characteristic_uuid)?;
					peripheral.subscribe(&c).await.map_err(failed)
				})
				.await
		})
	}
}

#[cfg(any(target_os = "windows", test))]
fn requires_authentication(error: &str) -> bool {
	error.to_ascii_lowercase().contains("0x80650005")
}

/// Completes Windows' confirmation-only ceremony after the player requested a device connection. Devices requiring PIN
/// entry must be paired in system settings; no PIN is guessed or collected here.
#[cfg(target_os = "windows")]
async fn pair_windows(peripheral: &Peripheral) -> Result<(), String> {
	use windows::Devices::Bluetooth::BluetoothLEDevice;
	use windows::Devices::Enumeration::{DeviceInformationCustomPairing, DevicePairingKinds, DevicePairingRequestedEventArgs};
	use windows::Foundation::TypedEventHandler;

	let pair = async {
		let properties = peripheral
			.properties()
			.await
			.map_err(|e| e.to_string())?
			.ok_or("Device is no longer available")?;
		let device = BluetoothLEDevice::FromBluetoothAddressAsync(properties.address.into())
			.map_err(|e| e.to_string())?
			.await
			.map_err(|e| e.to_string())?;
		let pairing = device
			.DeviceInformation()
			.and_then(|info| info.Pairing())
			.map_err(|e| e.to_string())?;
		if pairing.IsPaired().map_err(|e| e.to_string())? {
			return Err(
				"PAIRING_STALE: Device is already paired but authentication failed. Remove it in system Bluetooth settings and pair again."
					.to_owned(),
			);
		}
		let custom = pairing.Custom().map_err(|e| e.to_string())?;
		let token = {
			let handler = TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(|_, args| {
				let args = args.ok()?;
				if args.PairingKind()? == DevicePairingKinds::ConfirmOnly {
					args.Accept()?;
				}
				Ok(())
			});
			custom.PairingRequested(&handler).map_err(|e| e.to_string())?
		};
		// Keep the handler installed until completion or timeout, then always remove it.
		let outcome = tokio::time::timeout(Duration::from_secs(45), async {
			let result = custom
				.PairAsync(DevicePairingKinds::ConfirmOnly)
				.map_err(|e| e.to_string())?
				.await
				.map_err(|e| e.to_string())?;
			pairing_result(result.Status().map_err(|e| e.to_string())?.0)
		})
		.await;
		let _ = custom.RemovePairingRequested(token);
		outcome.map_err(|_| "PAIRING_TIMEOUT: Windows pairing timed out".to_owned())?
	};
	tokio::time::timeout(Duration::from_secs(55), pair)
		.await
		.map_err(|_| "PAIRING_TIMEOUT: Windows pairing timed out".to_owned())?
		.map_err(|error| {
			if error.starts_with("PAIRING_") {
				error
			} else {
				format!("PAIRING_FAILED: {error}")
			}
		})
}

/// Stable error categories cross into the engine; the host translates the player-facing instructions.
#[cfg(any(target_os = "windows", test))]
fn pairing_result(status: i32) -> Result<(), String> {
	match status {
		0 | 3 => Ok(()), // Paired / AlreadyPaired
		7 => Err("PAIRING_TIMEOUT: Authentication timed out".to_owned()),
		4 | 14 | 17 => Err(format!("PAIRING_REJECTED: Windows pairing status {status}")),
		18 => Err("PAIRING_STALE: The device already has an association".to_owned()),
		_ => Err(format!(
			"PAIRING_FAILED: Windows pairing status {status}. Put the device in pairing mode or pair in system settings."
		)),
	}
}

#[cfg(test)]
mod tests {
	use super::{pairing_result, requires_authentication};

	#[test]
	fn pairing_outcomes_preserve_actionable_reasons() {
		assert!(pairing_result(0).is_ok());
		assert!(pairing_result(3).is_ok());
		assert!(pairing_result(7).unwrap_err().starts_with("PAIRING_TIMEOUT:"));
		assert!(pairing_result(14).unwrap_err().starts_with("PAIRING_REJECTED:"));
		assert!(pairing_result(18).unwrap_err().starts_with("PAIRING_STALE:"));
		assert!(pairing_result(16).unwrap_err().starts_with("PAIRING_FAILED:"));
	}

	#[test]
	fn only_authentication_errors_trigger_pairing() {
		assert!(requires_authentication(
			"Error { code: HRESULT(0x80650005), message: authentication required }"
		));
		assert!(requires_authentication("HRESULT(0X80650005)"));
		assert!(!requires_authentication("Not connected"));
		assert!(!requires_authentication("HRESULT(0x800704C7)"));
	}
}
