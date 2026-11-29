//! OpenBikeControl over the network: a plain TCP connection to the device, and mDNS discovery of devices on the local
//! network.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Instant;

use super::transport::{Error, ErrorKind};
use super::{DeviceRef, log};
use crate::obc::{self, ButtonState, StreamParser};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a waiting read wakes up to check how long the device has been silent.
const READ_POLL: Duration = Duration::from_secs(5);
/// Two and a half of the longest status intervals the protocol suggests.
const STATUS_SILENCE: Duration = Duration::from_secs(150);

pub enum TcpEvent {
	Connected,
	Button(ButtonState),
	/// The link ended: with the failure, or with `None` when the device closed it.
	Closed(Option<Error>),
}

fn io_error(error: std::io::Error) -> Error {
	use std::io::ErrorKind as Io;
	let kind = match error.kind() {
		Io::ConnectionRefused => ErrorKind::Refused,
		Io::TimedOut => ErrorKind::NoAnswer,
		_ => ErrorKind::Failed,
	};
	Error::new(kind, error.to_string())
}

/// Runs one TCP link until it ends. Abort the task to close it.
///
/// A device that vanishes without closing the connection (a phone that drops off Wi-Fi) would leave the read blocked
/// for good, with a brake or steer still held. The protocol has no keepalive, but asks devices to send a status message
/// every 30 to 60 seconds; a device that sent one and then stays silent far longer is taken as gone. Devices that never
/// send status are left to TCP keepalive, since button messages only come when something changes.
pub async fn run_tcp(host: String, port: u16, app_info: Vec<u8>, events: UnboundedSender<TcpEvent>) {
	let result = async {
		let addresses = tokio::net::lookup_host((host.as_str(), port))
			.await
			.map_err(|e| Error::new(ErrorKind::UnknownHost, e.to_string()))?;
		let address = addresses
			.into_iter()
			.next()
			.ok_or_else(|| Error::new(ErrorKind::UnknownHost, host.clone()))?;
		let mut stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
			.await
			.map_err(|_| Error::new(ErrorKind::NoAnswer, "Connecting timed out"))?
			.map_err(io_error)?;
		stream.set_nodelay(true).map_err(io_error)?;
		socket2::SockRef::from(&stream).set_keepalive(true).map_err(io_error)?;
		stream.write_all(&app_info).await.map_err(io_error)?;
		let _ = events.send(TcpEvent::Connected);
		let mut parser = StreamParser::default();
		let mut buffer = [0u8; 256];
		let mut last_heard = Instant::now();
		loop {
			match tokio::time::timeout(READ_POLL, stream.read(&mut buffer)).await {
				Err(_) => {
					if parser.saw_status() && last_heard.elapsed() > STATUS_SILENCE {
						return Err(Error::new(ErrorKind::NoAnswer, "No device status for 150 s"));
					}
				}
				Ok(Ok(0)) => return Ok(()),
				Ok(Ok(read)) => {
					last_heard = Instant::now();
					parser.feed(&buffer[..read], &mut |button| {
						let _ = events.send(TcpEvent::Button(button));
					});
				}
				Ok(Err(error)) => return Err(io_error(error)),
			}
		}
	}
	.await;
	let _ = events.send(TcpEvent::Closed(result.err()));
}

/// Browses for OpenBikeControl devices while it exists.
pub struct Mdns {
	daemon: mdns_sd::ServiceDaemon,
	devices: Arc<Mutex<HashMap<String, DeviceRef>>>,
}

impl Mdns {
	pub fn start() -> Result<Mdns, String> {
		let daemon = mdns_sd::ServiceDaemon::new().map_err(|e| e.to_string())?;
		// mDNS only travels on the local link; loopback and IPv6 only add noise for these devices.
		let _ = daemon.disable_interface(vec![mdns_sd::IfKind::IPv6, mdns_sd::IfKind::LoopbackV4]);
		let receiver = daemon.browse(obc::MDNS_TYPE).map_err(|e| e.to_string())?;
		let devices: Arc<Mutex<HashMap<String, DeviceRef>>> = Arc::default();
		let found = devices.clone();
		std::thread::Builder::new()
			.name("velocore-mdns".into())
			.spawn(move || {
				while let Ok(event) = receiver.recv() {
					match event {
						mdns_sd::ServiceEvent::ServiceResolved(info) => {
							let Some(host) = info.get_addresses_v4().into_iter().next() else {
								continue;
							};
							if info.get_port() == 0 {
								continue;
							}
							let full = info.get_fullname().to_owned();
							let instance = full.strip_suffix(obc::MDNS_TYPE).unwrap_or(&full).trim_end_matches('.').to_owned();
							let property = |key| info.get_property_val_str(key).filter(|v| !v.trim().is_empty()).map(str::to_owned);
							let device = DeviceRef::Network {
								key: format!("net:{}", property("id").unwrap_or_else(|| instance.clone())),
								name: property("name").unwrap_or(instance),
								host: host.to_string(),
								port: info.get_port(),
							};
							found.lock().unwrap().insert(full, device);
						}
						mdns_sd::ServiceEvent::ServiceRemoved(_, full) => {
							found.lock().unwrap().remove(&full);
						}
						_ => {}
					}
				}
			})
			.map_err(|e| e.to_string())?;
		log::info("Browsing for OpenBikeControl devices on the network".into());
		Ok(Mdns { daemon, devices })
	}

	pub fn devices(&self) -> Vec<DeviceRef> {
		self.devices.lock().unwrap().values().cloned().collect()
	}
}

impl Drop for Mdns {
	fn drop(&mut self) {
		let _ = self.daemon.shutdown();
	}
}
