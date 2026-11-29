//! What the engine needs from a Bluetooth stack. [`super::btle`] implements it over btleplug, [`super::fake`] with
//! simulated devices for tests and for trying a game without hardware.

use std::future::Future;
use std::pin::Pin;

use serde::Serialize;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
pub type BoxFut<T> = Pin<Box<dyn Future<Output = Result<T, Error>> + Send + 'static>>;
#[cfg(target_arch = "wasm32")]
pub type BoxFut<T> = Pin<Box<dyn Future<Output = Result<T, Error>> + 'static>>;

/// Native transports cross threads; browser transports own thread-local JavaScript objects.
#[cfg(not(target_arch = "wasm32"))]
pub trait PlatformTransport: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync> PlatformTransport for T {}
#[cfg(target_arch = "wasm32")]
pub trait PlatformTransport {}
#[cfg(target_arch = "wasm32")]
impl<T> PlatformTransport for T {}

/// A device seen while scanning.
#[derive(Debug, Clone, PartialEq)]
pub struct Advertisement {
	/// Stable platform identifier: a MAC address, or a UUID on macOS.
	pub id: String,
	pub name: String,
	pub rssi: i16,
	pub services: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TransportEvent {
	Device(Advertisement),
	/// A connected device dropped its link.
	Disconnected(String),
	/// A notification or indication arrived.
	Notification {
		device: String,
		characteristic: Uuid,
		value: Vec<u8>,
	},
	/// System pairing started or ended for a device.
	Pairing {
		device: String,
		active: bool,
	},
}

pub type EventSender = UnboundedSender<TransportEvent>;

/// Every call returns at once; the work happens in the returned future, which owns everything it needs.
pub trait Transport: PlatformTransport + 'static {
	/// Finds a usable adapter. Fails with a short reason ("switched off", "no adapter found") when there is none; may
	/// be repeated, since the user may switch Bluetooth on later.
	fn open(&self) -> BoxFut<String>;
	fn start_scan(&self) -> BoxFut<()>;
	fn stop_scan(&self) -> BoxFut<()>;
	/// Connects to a device seen by a scan and discovers its services.
	fn connect(&self, id: &str) -> BoxFut<Vec<Uuid>>;
	/// Discovers services again, for a live connection whose cached list is incomplete.
	fn refresh_services(&self, id: &str) -> BoxFut<Vec<Uuid>>;
	fn disconnect(&self, id: &str) -> BoxFut<()>;
	fn read(&self, id: &str, service: Uuid, characteristic: Uuid) -> BoxFut<Vec<u8>>;
	fn write(&self, id: &str, service: Uuid, characteristic: Uuid, data: Vec<u8>, with_response: bool) -> BoxFut<()>;
	/// Enables notifications, or indications for characteristics that only support those.
	fn subscribe(&self, id: &str, service: Uuid, characteristic: Uuid) -> BoxFut<()>;
}

/// Why something failed, as a stable category the host translates for the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i32)]
pub enum ErrorKind {
	Failed = 1,
	/// The device did not show up in a scan in time.
	NotFound = 2,
	/// The device or platform did not answer in time.
	NoAnswer = 3,
	/// A network device refused the connection.
	Refused = 4,
	UnknownHost = 5,
	/// The device is paired but authentication failed; remove the pairing in the system settings and pair again.
	PairingStale = 6,
	PairingTimeout = 7,
	PairingRejected = 8,
	PairingFailed = 9,
	/// The platform returned no services.
	DiscoveryFailed = 10,
	/// The device needs authentication the platform did not start.
	Authentication = 11,
	/// The device does not offer the service the role needs.
	MissingService = 12,
	/// An established link went away.
	Lost = 13,
	/// A network device closed the connection.
	Closed = 14,
	/// There is no usable Bluetooth adapter.
	Unavailable = 15,
	/// This transport or browser cannot provide the requested capability.
	Unsupported = 16,
	/// A browser or platform requires explicit user authorization.
	PermissionDenied = 17,
	/// The user dismissed device selection.
	Cancelled = 18,
}

impl ErrorKind {
	/// Failures that need the player's attention; they are not retried in the background.
	pub fn needs_player(self) -> bool {
		matches!(
			self,
			ErrorKind::PermissionDenied
				| ErrorKind::Cancelled
				| ErrorKind::Unsupported
				| ErrorKind::PairingStale
				| ErrorKind::PairingTimeout
				| ErrorKind::PairingRejected
				| ErrorKind::PairingFailed
				| ErrorKind::Authentication
		)
	}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
	pub kind: ErrorKind,
	/// English platform text for logs; never meant for the player.
	pub detail: String,
}

impl Error {
	pub fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
		Error {
			kind,
			detail: detail.into(),
		}
	}

	/// Sorts a platform message into a category by the prefixes the Bluetooth backend uses.
	pub fn platform(detail: impl Into<String>) -> Self {
		let detail = detail.into();
		let kind = [
			("PAIRING_STALE:", ErrorKind::PairingStale),
			("PAIRING_TIMEOUT:", ErrorKind::PairingTimeout),
			("PAIRING_REJECTED:", ErrorKind::PairingRejected),
			("PAIRING_FAILED:", ErrorKind::PairingFailed),
			("SERVICE_DISCOVERY_FAILED:", ErrorKind::DiscoveryFailed),
		]
		.into_iter()
		.find(|(prefix, _)| detail.starts_with(prefix))
		.map(|(_, kind)| kind)
		.unwrap_or(if detail.to_ascii_lowercase().contains("0x80650005") {
			ErrorKind::Authentication
		} else {
			ErrorKind::Failed
		});
		Error { kind, detail }
	}
}

impl std::fmt::Display for Error {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{:?}: {}", self.kind, self.detail)
	}
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn platform_messages_keep_actionable_categories() {
		assert_eq!(Error::platform("PAIRING_TIMEOUT: x").kind, ErrorKind::PairingTimeout);
		assert_eq!(Error::platform("PAIRING_STALE: x").kind, ErrorKind::PairingStale);
		assert_eq!(Error::platform("HRESULT(0X80650005)").kind, ErrorKind::Authentication);
		assert_eq!(Error::platform("Not connected").kind, ErrorKind::Failed);
		assert!(ErrorKind::Authentication.needs_player() && !ErrorKind::Lost.needs_player());
	}
}
