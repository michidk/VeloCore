//! One physical device often plays several roles at once (a smart trainer that is also a power meter and a heart rate
//! source), and a platform allows only one connection per device. [`Links`] hands every role its own share of one
//! connection: the link is made for the first role, closed when the last one lets go, and its loss reaches everyone.
//!
//! GATT operations on a link run one at a time, because platform Bluetooth stacks do not like overlapping them. After
//! a link is closed the next connection to the same device waits briefly until the platform has let go of it, since
//! connecting while the device is still disconnecting fails.

use super::execution::Shared as Arc;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::execution::{TaskFuture, boxed};
use futures::FutureExt;
use futures::future::Shared;
use uuid::Uuid;

use super::transport::{Error, ErrorKind, Transport};

const OPERATION_TIMEOUT: Duration = Duration::from_secs(15);
/// A subscription can start system pairing, which needs time for the user to respond.
pub const SUBSCRIBE_TIMEOUT: Duration = Duration::from_secs(65);
const CLOSE_WAIT: Duration = Duration::from_secs(5);

type Ready = Shared<TaskFuture<Result<Arc<Link>, Error>>>;

struct Slot {
	/// Tells a slot apart from a later one for the same device.
	id: u64,
	ready: Ready,
	holders: HashSet<u64>,
}

/// An open connection to one device.
pub struct Link {
	pub device: String,
	transport: Arc<dyn Transport>,
	services: Mutex<Vec<Uuid>>,
	operations: tokio::sync::Mutex<()>,
}

impl Link {
	pub fn services(&self) -> Vec<Uuid> {
		self.services.lock().unwrap().clone()
	}

	/// Runs one operation after every earlier one on this link has finished.
	async fn serial<T>(&self, timeout: Duration, operation: super::transport::BoxFut<T>) -> Result<T, Error> {
		super::execution::timeout(timeout, async {
			let _turn = self.operations.lock().await;
			operation.await
		})
		.await
		.map_err(|_| Error::new(ErrorKind::NoAnswer, "Bluetooth operation timed out"))?
	}

	pub async fn refresh_services(&self) -> Result<Vec<Uuid>, Error> {
		let services = self
			.serial(OPERATION_TIMEOUT, self.transport.refresh_services(&self.device))
			.await?;
		*self.services.lock().unwrap() = services.clone();
		Ok(services)
	}

	pub async fn read(&self, service: Uuid, characteristic: Uuid) -> Result<Vec<u8>, Error> {
		self.serial(OPERATION_TIMEOUT, self.transport.read(&self.device, service, characteristic))
			.await
	}

	pub async fn write(&self, service: Uuid, characteristic: Uuid, data: Vec<u8>, with_response: bool) -> Result<(), Error> {
		self.serial(
			OPERATION_TIMEOUT,
			self.transport.write(&self.device, service, characteristic, data, with_response),
		)
		.await
	}

	pub async fn subscribe(&self, service: Uuid, characteristic: Uuid, timeout: Duration) -> Result<(), Error> {
		self.serial(timeout, self.transport.subscribe(&self.device, service, characteristic))
			.await
	}
}

/// A role's share of a link; give it back with [`Links::release`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Holder(pub u64);

pub struct Links {
	transport: Arc<dyn Transport>,
	slots: Mutex<HashMap<String, Slot>>,
	closing: Mutex<HashMap<String, Shared<TaskFuture<()>>>>,
	next: AtomicU64,
}

impl Links {
	pub fn new(transport: Arc<dyn Transport>) -> Arc<Self> {
		Arc::new(Links {
			transport,
			slots: Mutex::default(),
			closing: Mutex::default(),
			next: AtomicU64::new(1),
		})
	}

	/// Whether a live link to the device exists; a connected peripheral need not keep advertising for a role to join.
	pub fn is_connected(&self, device: &str) -> bool {
		self.slots
			.lock()
			.unwrap()
			.get(device)
			.is_some_and(|slot| matches!(slot.ready.peek(), Some(Ok(_))))
	}

	/// Connects to the device, or joins the link already made for it.
	pub async fn acquire(self: &Arc<Self>, device: &str) -> Result<(Holder, Arc<Link>), Error> {
		let holder = Holder(self.next.fetch_add(1, Ordering::Relaxed));
		let (slot_id, ready) = {
			let mut slots = self.slots.lock().unwrap();
			let slot = slots.entry(device.to_owned()).or_insert_with(|| {
				let before = self.closing.lock().unwrap().get(device).cloned();
				let transport = self.transport.clone();
				let id = device.to_owned();
				let connect = async move {
					if let Some(before) = before {
						before.await;
					}
					let services = transport.connect(&id).await?;
					Ok(Arc::new(Link {
						device: id,
						transport,
						services: Mutex::new(services),
						operations: Default::default(),
					}))
				};
				Slot {
					id: self.next.fetch_add(1, Ordering::Relaxed),
					ready: boxed(connect).shared(),
					holders: HashSet::new(),
				}
			});
			slot.holders.insert(holder.0);
			(slot.id, slot.ready.clone())
		};
		match ready.await {
			Ok(link) => {
				// The link may have been lost or closed while this role waited for it.
				if self
					.slots
					.lock()
					.unwrap()
					.get(device)
					.is_some_and(|s| s.id == slot_id && s.holders.contains(&holder.0))
				{
					Ok((holder, link))
				} else {
					Err(Error::new(ErrorKind::Lost, "The link closed while connecting"))
				}
			}
			Err(error) => {
				let mut slots = self.slots.lock().unwrap();
				if slots.get(device).is_some_and(|s| s.id == slot_id) {
					slots.remove(device);
				}
				Err(error)
			}
		}
	}

	/// Whether this share still belongs to a live link.
	pub fn holds(&self, device: &str, holder: Holder) -> bool {
		self.slots
			.lock()
			.unwrap()
			.get(device)
			.is_some_and(|s| s.holders.contains(&holder.0))
	}

	/// Gives up one role's share. The last share closes the link.
	pub fn release(self: &Arc<Self>, device: &str, holder: Holder) {
		let ready = {
			let mut slots = self.slots.lock().unwrap();
			let Some(slot) = slots.get_mut(device) else { return };
			if !slot.holders.remove(&holder.0) || !slot.holders.is_empty() {
				return;
			}
			slots.remove(device).map(|s| s.ready)
		};
		let Some(ready) = ready else { return };
		let transport = self.transport.clone();
		let id = device.to_owned();
		let done = boxed(async move {
			// A link still being made is closed as soon as it is up.
			if ready.await.is_ok() {
				let _ = super::execution::timeout(CLOSE_WAIT, transport.disconnect(&id)).await;
			}
		})
		.shared();
		self.closing.lock().unwrap().insert(device.to_owned(), done.clone());
		let links = self.clone();
		let id = device.to_owned();
		super::execution::spawn(async move {
			done.clone().await;
			let mut closing = links.closing.lock().unwrap();
			if closing.get(&id).is_some_and(|c| c.ptr_eq(&done)) {
				closing.remove(&id);
			}
		});
	}

	/// The platform reported the device gone: drops the link and returns every share that used it.
	pub fn lost(&self, device: &str) -> Vec<Holder> {
		let slot = self.slots.lock().unwrap().remove(device);
		slot.map(|s| s.holders.into_iter().map(Holder).collect()).unwrap_or_default()
	}

	/// Closes every link and waits, at most `timeout`, until the platform has let go of them.
	pub async fn close_all(&self, timeout: Duration) {
		let slots: Vec<(String, Slot)> = self.slots.lock().unwrap().drain().collect();
		let closing: Vec<_> = self.closing.lock().unwrap().values().cloned().collect();
		let transport = self.transport.clone();
		let all = slots.into_iter().map(|(id, slot)| {
			let transport = transport.clone();
			boxed(async move {
				if slot.ready.await.is_ok() {
					let _ = transport.disconnect(&id).await;
				}
			})
		});
		let _ = super::execution::timeout(
			timeout,
			futures::future::join(futures::future::join_all(all), futures::future::join_all(closing)),
		)
		.await;
	}
}
