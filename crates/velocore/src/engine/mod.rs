//! Runs the protocols against real devices. One task owns every device role (trainer, power meter, heart rate strap,
//! controller): it connects and reconnects, shares one link per device, routes notifications, paces the trainer and
//! keeps the virtual gear. The game talks to it through [`Handle`]: commands go in without waiting, and the game reads a
//! [`Snapshot`] and drains [`Event`]s once per frame.

#[cfg(all(feature = "ble", not(target_arch = "wasm32")))]
mod btle;
mod control;
mod execution;
pub mod fake;
mod links;
#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
mod net;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
pub mod transport;

use execution::Shared as Arc;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use execution::Instant;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;
use uuid::Uuid;

use control::Control;
pub use control::{ControlOwner, Diagnostics, Support};
use links::{Holder, Link, Links};
pub use transport::{Advertisement, Error, ErrorKind, Transport, TransportEvent};

use crate::ftms::{self, ControlMode, ControlTarget, TrainerTelemetry};
use crate::pacing::{Pacer, Ride, Tuning};
use crate::sensors::{self, Reading};
use crate::shifting::{GearConfig, Gearbox};
use crate::{limits, obc};

const TICK: Duration = Duration::from_millis(50);
const FIND_TIMEOUT: Duration = Duration::from_secs(15);
/// A device counts as reachable without a new scan if it was seen this recently.
const FRESH: Duration = Duration::from_secs(20);
const MIN_RETRY: Duration = Duration::from_secs(4);
const MAX_RETRY: Duration = Duration::from_secs(30);
const REOPEN_BLUETOOTH: Duration = Duration::from_secs(10);
/// Time the flat-road command gets to reach the trainer on shutdown, before the links close.
const NEUTRAL_WAIT_ON_SHUTDOWN: Duration = Duration::from_millis(400);
const MAX_EVENTS: usize = 1024;

pub(crate) mod log {
	/// Minimal logging to stderr, so the library needs no logging framework. `VELOCORE_QUIET` silences it.
	pub fn info(message: String) {
		if std::env::var_os("VELOCORE_QUIET").is_none() {
			eprintln!("[velocore] {message}");
		}
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Role {
	Trainer = 0,
	PowerMeter = 1,
	HeartRate = 2,
	Controller = 3,
}

impl Role {
	pub const ALL: [Role; 4] = [Role::Trainer, Role::PowerMeter, Role::HeartRate, Role::Controller];

	pub fn from_u8(value: u8) -> Option<Role> {
		Role::ALL.get(value as usize).copied()
	}

	/// The service a device needs for this role, and the characteristic whose notifications carry its data.
	fn profile(self) -> (Uuid, Uuid) {
		match self {
			Role::Trainer => (ftms::SERVICE, ftms::INDOOR_BIKE_DATA),
			Role::PowerMeter => (sensors::CYCLING_POWER_SERVICE, sensors::CYCLING_POWER_MEASUREMENT),
			Role::HeartRate => (sensors::HEART_RATE_SERVICE, sensors::HEART_RATE_MEASUREMENT),
			Role::Controller => (obc::BLE_SERVICE, obc::BLE_BUTTON_STATE),
		}
	}

	fn for_services(services: &[Uuid]) -> Vec<Role> {
		Role::ALL.into_iter().filter(|r| services.contains(&r.profile().0)).collect()
	}
}

/// A device a role connects to. Hosts store it as JSON to reconnect on the next start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub enum DeviceRef {
	Bluetooth {
		id: String,
		#[serde(default)]
		name: String,
	},
	/// An OpenBikeControl device on the network. A key of the form `net:<id>` is looked up through mDNS before each
	/// attempt, since its address can change; any other key connects to `host` and `port` directly.
	Network {
		key: String,
		#[serde(default)]
		name: String,
		#[serde(default)]
		host: String,
		#[serde(default)]
		port: u16,
	},
}

impl DeviceRef {
	pub fn name(&self) -> &str {
		let (DeviceRef::Bluetooth { name, .. } | DeviceRef::Network { name, .. }) = self;
		name
	}

	fn bluetooth_id(&self) -> Option<&str> {
		match self {
			DeviceRef::Bluetooth { id, .. } => Some(id),
			DeviceRef::Network { .. } => None,
		}
	}

	fn needs_mdns(&self) -> bool {
		matches!(self, DeviceRef::Network { key, .. } if key.starts_with("net:"))
	}
}

/// A device found by scanning or by network discovery, with the roles it can take.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiscoveredDevice {
	#[serde(flatten)]
	pub device: DeviceRef,
	pub rssi: Option<i16>,
	pub roles: Vec<Role>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ConnectionState {
	Disconnected = 0,
	Connecting = 1,
	Connected = 2,
}

/// The user's settings. Hosts own the storage and pass them in whenever they change.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
	/// Send the game's terrain to the trainer as resistance.
	pub resistance_enabled: bool,
	pub intensity: f64,
	pub grade_smoothing_s: f64,
	pub virtual_shifting: bool,
	pub wheel_circumference_m: f64,
	pub control_mode: ControlMode,
	/// Reconnect remembered devices in the background.
	pub auto_reconnect: bool,
}

impl Default for Settings {
	fn default() -> Self {
		Settings {
			resistance_enabled: true,
			intensity: limits::DEFAULT_INTENSITY,
			grade_smoothing_s: limits::DEFAULT_GRADE_SMOOTHING_S,
			virtual_shifting: true,
			wheel_circumference_m: limits::DEFAULT_WHEEL_CIRCUMFERENCE_M,
			control_mode: ControlMode::Sim,
			auto_reconnect: true,
		}
	}
}

/// One role's connection, as the snapshot shows it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct RoleStatus {
	/// A [`ConnectionState`].
	pub state: u8,
	/// 1 while the system shows a pairing prompt for the role's device.
	pub pairing: u8,
	/// The [`ErrorKind`] that ended the last attempt, or 0.
	pub error: i32,
}

/// Everything the game reads each frame. Missing measurements are NaN, never stale zeroes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Snapshot {
	/// 0 while the adapter is being opened, 1 when Bluetooth works, 2 when it is unavailable.
	pub bluetooth: u8,
	pub scanning: u8,
	pub network_discovery: u8,
	/// A [`Support`] value of the connected trainer's resistance control, or 0 without a trainer.
	pub trainer_control: u8,
	/// Indexed by [`Role`].
	pub roles: [RoleStatus; 4],
	/// The rider's power: a power meter's when fresh, otherwise the trainer's.
	pub power_watts: f64,
	pub cadence_rpm: f64,
	pub speed_kmh: f64,
	/// A plausible strap value, otherwise the heart rate the trainer relays.
	pub heart_rate_bpm: f64,
	pub gear: i32,
	pub gear_ratio: f64,
	/// -1 (left) to +1 (right).
	pub steering: f64,
	/// A calibrated handlebar angle in degrees, positive right; NaN when the controller has none.
	pub steering_angle_deg: f64,
	pub brake: f64,
	/// The grade last asked of the trainer, and the last one it acknowledged.
	pub requested_grade_percent: f64,
	pub acknowledged_grade_percent: f64,
}

impl Default for Snapshot {
	fn default() -> Self {
		Snapshot {
			bluetooth: 0,
			scanning: 0,
			network_discovery: 0,
			trainer_control: 0,
			roles: [RoleStatus::default(); 4],
			power_watts: f64::NAN,
			cadence_rpm: f64::NAN,
			speed_kmh: f64::NAN,
			heart_rate_bpm: f64::NAN,
			gear: Gearbox::default().gear,
			gear_ratio: Gearbox::default().ratio(),
			steering: 0.0,
			steering_angle_deg: f64::NAN,
			brake: 0.0,
			requested_grade_percent: f64::NAN,
			acknowledged_grade_percent: f64::NAN,
		}
	}
}

impl Snapshot {
	pub fn role(&self, role: Role) -> RoleStatus {
		self.roles[role as usize]
	}
}

/// Something the game may want to react to, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
	Bluetooth {
		available: bool,
		reason: String,
	},
	Role {
		role: Role,
		state: ConnectionState,
		device: Option<DeviceRef>,
		error: Option<ErrorKind>,
		detail: Option<String>,
	},
	Pairing {
		device: String,
		active: bool,
	},
	/// The virtual gear changed, by `delta` gears or to an absolute gear.
	Gear {
		gear: i32,
		ratio: f64,
		delta: i32,
	},
	/// A controller's menu button (0x10..0x16) or custom action (0x80..0x9F, 0x24, 0x40, 0x44), once per press.
	Press {
		button: u8,
	},
}

enum Command {
	Scan(Duration),
	StopScan,
	Connect(Role, DeviceRef),
	Disconnect(Role),
	Remember(Role, Option<DeviceRef>),
	Settings(Settings),
	Gears(GearConfig),
	Workout(Option<f64>),
	Ride(Option<Ride>),
	ExternalRatio(Option<f64>),
	Shift(i32),
	SetGear(i32),
	NetworkDiscovery(bool),
	App(String, String),
	Pause,
	Shutdown(oneshot::Sender<()>),
}

enum Internal {
	Opened(Result<String, Error>),
	Find(String, oneshot::Sender<Result<(), Error>>),
	Attempted(Role, u64, Result<(Holder, Arc<Link>), Error>),
	#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
	Tcp(u64, net::TcpEvent),
}

#[derive(Debug, Clone)]
struct Seen {
	ad: Advertisement,
	at: Instant,
}

#[derive(Default)]
struct Shared {
	snapshot: Mutex<Snapshot>,
	events: Mutex<VecDeque<Event>>,
	seen: Mutex<HashMap<String, Seen>>,
	network: Mutex<Vec<DeviceRef>>,
	diagnostics: Mutex<Option<Diagnostics>>,
}

/// The game's side of a running engine. Every method returns at once.
#[derive(Clone)]
pub struct Handle {
	commands: UnboundedSender<Command>,
	shared: Arc<Shared>,
}

impl Handle {
	/// Whether the actor has stopped accepting commands.
	pub fn is_closed(&self) -> bool {
		self.commands.is_closed()
	}

	fn send(&self, command: Command) {
		let _ = self.commands.send(command);
	}

	/// Scans for Bluetooth devices for the given time, or longer if a scan is already running.
	pub fn scan(&self, duration: Duration) {
		self.send(Command::Scan(duration));
	}

	pub fn stop_scan(&self) {
		self.send(Command::StopScan);
	}

	/// Connects a role on the player's request and remembers the device for reconnecting. Clears an earlier deliberate
	/// disconnect. A device can hold several roles over one shared link.
	pub fn connect(&self, role: Role, device: DeviceRef) {
		self.send(Command::Connect(role, device));
	}

	/// Disconnects a role on the player's request; it stays disconnected until the next [`Handle::connect`].
	pub fn disconnect(&self, role: Role) {
		self.send(Command::Disconnect(role));
	}

	/// Sets the device a role reconnects to in the background, such as one saved in the host's config, or forgets it.
	pub fn remember(&self, role: Role, device: Option<DeviceRef>) {
		self.send(Command::Remember(role, device));
	}

	pub fn set_gears(&self, config: GearConfig) {
		self.send(Command::Gears(config));
	}

	/// A workout exclusively owns the trainer until cleared. Invalid targets are rejected synchronously.
	pub fn set_workout_power(&self, watts: Option<f64>) -> Result<(), &'static str> {
		if watts.is_some_and(|w| !w.is_finite() || !(0.0..=32767.0).contains(&w)) {
			return Err("invalid workout power");
		}
		self.send(Command::Workout(watts));
		Ok(())
	}

	pub fn set_settings(&self, settings: Settings) {
		self.send(Command::Settings(settings));
	}

	/// Discards road, workout and sensor state after suspension. Hosts must submit a new ride to resume.
	pub fn pause(&self) {
		self.send(Command::Pause);
	}

	/// What the ridden vehicle feels; `None` when nothing is ridden, which returns the trainer to a flat road.
	pub fn set_ride(&self, ride: Option<Ride>) {
		self.send(Command::Ride(ride));
	}

	/// A ratio from the game's own drivetrain, used instead of the engine's virtual gear while set.
	pub fn set_external_ratio(&self, ratio: Option<f64>) {
		self.send(Command::ExternalRatio(ratio));
	}

	/// Moves the virtual gear, for keyboard shift keys and the like. Controller shift buttons move it on their own.
	pub fn shift(&self, delta: i32) {
		self.send(Command::Shift(delta));
	}

	pub fn set_gear(&self, gear: i32) {
		self.send(Command::SetGear(gear));
	}

	/// Looks for OpenBikeControl devices on the network, for a device picker.
	pub fn set_network_discovery(&self, on: bool) {
		self.send(Command::NetworkDiscovery(on));
	}

	/// The app name and version controllers are told about.
	pub fn set_app(&self, id: &str, version: &str) {
		self.send(Command::App(id.to_owned(), version.to_owned()));
	}

	pub fn snapshot(&self) -> Snapshot {
		*self.shared.snapshot.lock().unwrap()
	}

	pub fn poll_event(&self) -> Option<Event> {
		self.shared.events.lock().unwrap().pop_front()
	}

	/// Devices that can take a role: Bluetooth devices seen recently, named ones first, then by signal strength, then
	/// network controllers.
	pub fn devices(&self) -> Vec<DiscoveredDevice> {
		let mut list: Vec<DiscoveredDevice> = self
			.shared
			.seen
			.lock()
			.unwrap()
			.values()
			.filter_map(|seen| {
				let roles = Role::for_services(&seen.ad.services);
				(!roles.is_empty()).then(|| DiscoveredDevice {
					device: DeviceRef::Bluetooth {
						id: seen.ad.id.clone(),
						name: seen.ad.name.clone(),
					},
					rssi: Some(seen.ad.rssi),
					roles,
				})
			})
			.collect();
		list.sort_by_key(|d| (d.device.name().trim().is_empty(), std::cmp::Reverse(d.rssi)));
		let network = self.shared.network.lock().unwrap().clone();
		list.extend(network.into_iter().map(|device| DiscoveredDevice {
			device,
			rssi: None,
			roles: vec![Role::Controller],
		}));
		list
	}

	/// The trainer's control point state, for a debug display; `None` without a trainer.
	pub fn diagnostics(&self) -> Option<Diagnostics> {
		self.shared.diagnostics.lock().unwrap().clone()
	}

	/// Puts the trainer on a flat road, closes every link and stops discovery. Waits a few seconds at most.
	pub async fn shutdown(&self) {
		let (tx, rx) = oneshot::channel();
		self.send(Command::Shutdown(tx));
		let _ = execution::timeout(Duration::from_secs(5), rx).await;
	}
}

/// Which devices the engine talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
	/// The platform's Bluetooth stack.
	Bluetooth,
	/// Simulated devices, for trying a game without hardware.
	Simulated,
}

/// An engine with its own background threads, for hosts that are not async themselves.
#[cfg(not(target_arch = "wasm32"))]
pub struct Engine {
	handle: Handle,
	runtime: Option<tokio::runtime::Runtime>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Engine {
	pub fn new(backend: Backend) -> std::io::Result<Engine> {
		let runtime = tokio::runtime::Builder::new_multi_thread()
			.worker_threads(2)
			.thread_name("velocore")
			.enable_all()
			.build()?;
		let handle = runtime.block_on(async {
			let (events_tx, events_rx) = unbounded_channel();
			let transport: Arc<dyn Transport> = match backend {
				Backend::Simulated => Arc::new(fake::FakeTransport::new(events_tx)),
				#[cfg(all(feature = "ble", not(target_arch = "wasm32")))]
				Backend::Bluetooth => Arc::new(btle::BtleTransport::new(events_tx)),
				#[cfg(all(not(feature = "ble"), not(target_arch = "wasm32")))]
				Backend::Bluetooth => Arc::new(NoBluetooth(events_tx)),
			};
			start(transport, events_rx)
		});
		Ok(Engine {
			handle,
			runtime: Some(runtime),
		})
	}

	pub fn handle(&self) -> &Handle {
		&self.handle
	}
}

#[cfg(not(target_arch = "wasm32"))]
impl std::ops::Deref for Engine {
	type Target = Handle;

	fn deref(&self) -> &Handle {
		&self.handle
	}
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Engine {
	/// Shuts down cleanly: the trainer back on a flat road, every link closed.
	fn drop(&mut self) {
		if let Some(runtime) = self.runtime.take() {
			runtime.block_on(self.handle.shutdown());
			runtime.shutdown_timeout(Duration::from_secs(1));
		}
	}
}

#[cfg(all(not(feature = "ble"), not(target_arch = "wasm32")))]
struct NoBluetooth(#[allow(dead_code)] transport::EventSender);

#[cfg(all(not(feature = "ble"), not(target_arch = "wasm32")))]
impl Transport for NoBluetooth {
	fn open(&self) -> transport::BoxFut<String> {
		Box::pin(async { Err(Error::new(ErrorKind::Unavailable, "built without Bluetooth")) })
	}
	fn start_scan(&self) -> transport::BoxFut<()> {
		self.open_err()
	}
	fn stop_scan(&self) -> transport::BoxFut<()> {
		self.open_err()
	}
	fn connect(&self, _: &str) -> transport::BoxFut<Vec<Uuid>> {
		self.open_err()
	}
	fn refresh_services(&self, _: &str) -> transport::BoxFut<Vec<Uuid>> {
		self.open_err()
	}
	fn disconnect(&self, _: &str) -> transport::BoxFut<()> {
		self.open_err()
	}
	fn read(&self, _: &str, _: Uuid, _: Uuid) -> transport::BoxFut<Vec<u8>> {
		self.open_err()
	}
	fn write(&self, _: &str, _: Uuid, _: Uuid, _: Vec<u8>, _: bool) -> transport::BoxFut<()> {
		self.open_err()
	}
	fn subscribe(&self, _: &str, _: Uuid, _: Uuid) -> transport::BoxFut<()> {
		self.open_err()
	}
}

#[cfg(all(not(feature = "ble"), not(target_arch = "wasm32")))]
impl NoBluetooth {
	fn open_err<T: Send + 'static>(&self) -> transport::BoxFut<T> {
		Box::pin(async { Err(Error::new(ErrorKind::Unavailable, "built without Bluetooth")) })
	}
}

/// Starts the engine on the current Tokio runtime on native targets, or the local browser scheduler on Wasm.
pub fn start(transport: Arc<dyn Transport>, transport_events: UnboundedReceiver<TransportEvent>) -> Handle {
	let (commands, commands_rx) = unbounded_channel();
	let (internal, internal_rx) = unbounded_channel();
	let shared = Arc::new(Shared::default());
	let actor = Actor {
		links: Links::new(transport.clone()),
		transport,
		shared: shared.clone(),
		internal,
		started: Instant::now(),
		#[cfg(target_arch = "wasm32")]
		last_tick: Instant::now(),
		#[cfg(target_arch = "wasm32")]
		last_tick_wall: js_sys::Date::now(),
		bluetooth: Bluetooth::Opening,
		user_scan_until: None,
		scanning: false,
		searches: Vec::new(),
		roles: Role::ALL.map(RoleClient::new),
		holders: HashMap::new(),
		settings: Settings::default(),
		ride: None,
		workout: None,
		last_workout: None,
		external_ratio: None,
		gearbox: Gearbox::default(),
		pacer: Pacer::default(),
		control: None,
		telemetry: None,
		meter: None,
		strap: None,
		controls: obc::Controls::default(),
		app: ("velocore".into(), env!("CARGO_PKG_VERSION").into()),
		network_picker: false,
		#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
		mdns: None,
	};
	execution::spawn(actor.run(commands_rx, transport_events, internal_rx));
	Handle { commands, shared }
}

enum Bluetooth {
	Opening,
	Ready,
	Unavailable(String, Instant),
}

struct Search {
	device: String,
	deadline: Instant,
	reply: oneshot::Sender<Result<(), Error>>,
}

/// The connection life cycle of one role: connecting, reconnecting with growing delays while a device is remembered
/// (unless the player disconnected on purpose), and tearing down. Every attempt has a generation number, so results of
/// an attempt that has since been torn down are dropped, and a link that completes after its teardown is let go.
struct RoleClient {
	state: ConnectionState,
	device: Option<DeviceRef>,
	saved: Option<DeviceRef>,
	error: Option<Error>,
	generation: u64,
	user_disconnected: bool,
	next_attempt_at: Option<Instant>,
	retry_delay: Duration,
	link: Option<(Holder, Arc<Link>)>,
	tcp: Option<AbortHandle>,
	pairing: bool,
}

impl RoleClient {
	fn new(_: Role) -> Self {
		RoleClient {
			state: ConnectionState::Disconnected,
			device: None,
			saved: None,
			error: None,
			generation: 0,
			user_disconnected: false,
			next_attempt_at: None,
			retry_delay: MIN_RETRY,
			link: None,
			tcp: None,
			pairing: false,
		}
	}

	/// Whether an automatic attempt should start now. Each yes doubles the delay up to a limit; connecting resets it.
	fn auto_attempt_due(&mut self, wanted: bool, now: Instant) -> bool {
		if self.state != ConnectionState::Disconnected
			|| self.user_disconnected
			|| !wanted
			|| self.next_attempt_at.is_some_and(|at| now < at)
		{
			return false;
		}
		self.next_attempt_at = Some(now + self.retry_delay);
		self.retry_delay = (self.retry_delay * 2).min(MAX_RETRY);
		true
	}

	fn status(&self) -> RoleStatus {
		RoleStatus {
			state: self.state as u8,
			pairing: self.pairing as u8,
			error: self.error.as_ref().map_or(0, |e| e.kind as i32),
		}
	}
}

struct Actor {
	transport: Arc<dyn Transport>,
	links: Arc<Links>,
	shared: Arc<Shared>,
	internal: UnboundedSender<Internal>,
	started: Instant,
	#[cfg(target_arch = "wasm32")]
	last_tick: Instant,
	#[cfg(target_arch = "wasm32")]
	last_tick_wall: f64,
	bluetooth: Bluetooth,
	user_scan_until: Option<Instant>,
	scanning: bool,
	searches: Vec<Search>,
	roles: [RoleClient; 4],
	/// Which role holds which share of a link, so a lost link reaches every role on it.
	holders: HashMap<Holder, Role>,
	settings: Settings,
	ride: Option<Ride>,
	workout: Option<f64>,
	last_workout: Option<(f64, u64)>,
	external_ratio: Option<f64>,
	gearbox: Gearbox,
	pacer: Pacer,
	control: Option<Control>,
	telemetry: Option<TrainerTelemetry>,
	meter: Option<Reading>,
	strap: Option<Reading>,
	controls: obc::Controls,
	app: (String, String),
	network_picker: bool,
	#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
	mdns: Option<net::Mdns>,
}

impl Actor {
	async fn run(
		mut self,
		mut commands: UnboundedReceiver<Command>,
		mut transport: UnboundedReceiver<TransportEvent>,
		mut internal: UnboundedReceiver<Internal>,
	) {
		self.open_bluetooth();
		let mut tick = execution::interval(TICK);
		loop {
			tokio::select! {
				command = commands.recv() => match command {
					Some(Command::Shutdown(reply)) => {
						self.shutdown().await;
						let _ = reply.send(());
						return;
					}
					Some(command) => self.command(command),
					None => {
						self.shutdown().await;
						return;
					}
				},
				Some(event) = transport.recv() => self.transport_event(event),
				Some(message) = internal.recv() => self.internal(message),
				_ = tick.tick() => self.tick(),
			}
			self.publish();
		}
	}

	fn now_ms(&self) -> u64 {
		self.started.elapsed().as_millis() as u64
	}

	fn emit(&self, event: Event) {
		let mut events = self.shared.events.lock().unwrap();
		if events.len() >= MAX_EVENTS {
			events.pop_front();
		}
		events.push_back(event);
	}

	fn open_bluetooth(&mut self) {
		self.bluetooth = Bluetooth::Opening;
		let open = self.transport.open();
		let internal = self.internal.clone();
		execution::spawn(async move {
			let _ = internal.send(Internal::Opened(open.await));
		});
	}

	fn command(&mut self, command: Command) {
		#[cfg(target_arch = "wasm32")]
		if !matches!(command, Command::Pause) && self.browser_was_suspended() {
			self.last_tick = Instant::now();
			self.last_tick_wall = js_sys::Date::now();
			self.command(Command::Pause);
		}
		match command {
			Command::Scan(duration) => {
				let until = Instant::now() + duration;
				self.user_scan_until = Some(self.user_scan_until.map_or(until, |u| u.max(until)));
			}
			Command::StopScan => self.user_scan_until = None,
			Command::Pause => {
				self.ride = None;
				self.workout = None;
				self.last_workout = None;
				self.telemetry = None;
				self.meter = None;
				self.strap = None;
				self.controls.release_all();
				self.pacer.reset();
				if let Some(control) = &self.control {
					control.pause();
				}
			}
			Command::Connect(role, device) => {
				let client = &mut self.roles[role as usize];
				client.user_disconnected = false;
				client.retry_delay = MIN_RETRY;
				client.saved = Some(device.clone());
				client.error = None;
				self.begin(role, device);
			}
			Command::Disconnect(role) => {
				self.roles[role as usize].user_disconnected = true;
				self.teardown(role, None);
			}
			Command::Remember(role, device) => self.roles[role as usize].saved = device,
			Command::Settings(settings) => {
				if self.settings.control_mode != settings.control_mode {
					self.pacer.reset();
					if let Some(control) = &self.control {
						control.neutralize();
					}
				}
				self.settings = settings;
			}
			Command::Gears(config) => {
				if self.gearbox.configure(config) {
					self.gear_event(0);
				}
			}
			Command::Workout(watts) => {
				if self.workout != watts {
					self.last_workout = None;
					self.pacer.reset();
					if let Some(control) = &self.control {
						control.neutralize();
					}
				}
				self.workout = watts;
			}
			Command::Ride(ride) => self.ride = ride,
			Command::ExternalRatio(ratio) => self.external_ratio = ratio.filter(|r| r.is_finite() && *r > 0.0),
			Command::Shift(delta) => {
				if self.gearbox.shift(delta) {
					self.gear_event(delta);
				}
			}
			Command::SetGear(gear) => {
				let before = self.gearbox.gear;
				if self.gearbox.set(gear) {
					self.gear_event(self.gearbox.gear - before);
				}
			}
			Command::NetworkDiscovery(on) => self.network_picker = on,
			Command::App(id, version) => self.app = (id, version),
			Command::Shutdown(_) => unreachable!("handled by run"),
		}
	}

	fn gear_event(&self, delta: i32) {
		log::info(format!("Virtual gear {} (ratio {:.2})", self.gearbox.gear, self.gearbox.ratio()));
		self.emit(Event::Gear {
			gear: self.gearbox.gear,
			ratio: self.gearbox.ratio(),
			delta,
		});
	}

	fn app_info(&self) -> Vec<u8> {
		obc::encode_app_info(&self.app.0, &self.app.1, &obc::SUPPORTED_BUTTONS)
	}

	/// Ends whatever the role had open and starts a new attempt. The reason the last attempt ended stays visible until
	/// the role connects or the player retries.
	fn begin(&mut self, role: Role, device: DeviceRef) {
		let last = self.roles[role as usize].error.clone();
		self.teardown(role, last);
		let client = &mut self.roles[role as usize];
		client.state = ConnectionState::Connecting;
		client.device = Some(device.clone());
		let generation = client.generation;
		self.role_event(role);
		match device {
			DeviceRef::Bluetooth { id, .. } => {
				if let Bluetooth::Unavailable(reason, _) = &self.bluetooth {
					let error = Error::new(ErrorKind::Unavailable, reason.clone());
					self.teardown(role, Some(error));
					return;
				}
				let internal = self.internal.clone();
				let links = self.links.clone();
				execution::spawn(async move {
					let result = attempt(&internal, &links, role, &id).await;
					let _ = internal.send(Internal::Attempted(role, generation, result));
				});
			}
			#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
			DeviceRef::Network { host, port, .. } => {
				let (tx, mut rx) = unbounded_channel();
				let task = tokio::spawn(net::run_tcp(host, port, self.app_info(), tx));
				let internal = self.internal.clone();
				execution::spawn(async move {
					while let Some(event) = rx.recv().await {
						let _ = internal.send(Internal::Tcp(generation, event));
					}
				});
				self.roles[role as usize].tcp = Some(task.abort_handle());
			}
			#[cfg(any(not(feature = "network"), target_arch = "wasm32"))]
			DeviceRef::Network { .. } => self.teardown(role, Some(Error::new(ErrorKind::Unavailable, "built without network support"))),
		}
	}

	/// Drops the role's link and resets it to disconnected, with the reason the last attempt ended.
	fn teardown(&mut self, role: Role, reason: Option<Error>) {
		let client = &mut self.roles[role as usize];
		let was = (client.state, client.error.clone());
		client.generation += 1;
		client.state = ConnectionState::Disconnected;
		client.error = reason;
		client.pairing = false;
		if let Some(task) = client.tcp.take() {
			task.abort();
		}
		if let Some((holder, link)) = client.link.take() {
			self.holders.remove(&holder);
			self.links.release(&link.device, holder);
		}
		match role {
			Role::Trainer => {
				self.control = None;
				self.last_workout = None;
				self.telemetry = None;
				self.pacer.reset();
			}
			Role::PowerMeter => self.meter = None,
			Role::HeartRate => self.strap = None,
			Role::Controller => self.controls.release_all(),
		}
		let client = &self.roles[role as usize];
		if was != (client.state, client.error.clone()) {
			self.role_event(role);
		}
	}

	fn role_event(&self, role: Role) {
		let client = &self.roles[role as usize];
		self.emit(Event::Role {
			role,
			state: client.state,
			device: client.device.clone(),
			error: client.error.as_ref().map(|e| e.kind),
			detail: client.error.as_ref().map(|e| e.detail.clone()),
		});
	}

	fn connected(&mut self, role: Role) {
		let client = &mut self.roles[role as usize];
		client.state = ConnectionState::Connected;
		client.error = None;
		client.retry_delay = MIN_RETRY;
		let name = client.device.as_ref().map(|d| d.name().to_owned()).unwrap_or_default();
		log::info(format!("Connected {role:?} {name}"));
		match role {
			Role::Trainer => {
				if let Some((_, link)) = &client.link {
					let control = Control::new(link.clone());
					execution::spawn(control.clone().initialise());
					self.control = Some(control);
					self.pacer.reset();
					if let Some(control) = &self.control {
						control.neutralize();
					}
				}
			}
			Role::Controller => {
				self.controls.release_all();
				if let Some((_, link)) = &client.link {
					// Telling the device what is consumed is optional; failures are ignored.
					let (link, info) = (link.clone(), self.app_info());
					execution::spawn(async move {
						let _ = link.write(obc::BLE_SERVICE, obc::BLE_APP_INFO, info, false).await;
					});
				}
			}
			_ => {}
		}
		self.role_event(role);
	}

	/// An attempt failed or an established link went away.
	fn fail(&mut self, role: Role, error: Error) {
		log::info(format!("{role:?}: {error}"));
		if error.kind.needs_player() {
			// Authentication needs the player's attention; pairing ceremonies are not repeated in the background.
			self.roles[role as usize].user_disconnected = true;
		}
		self.teardown(role, Some(error));
	}

	fn internal(&mut self, message: Internal) {
		match message {
			Internal::Opened(Ok(info)) => {
				log::info(format!("Bluetooth adapter: {info}"));
				self.bluetooth = Bluetooth::Ready;
				self.emit(Event::Bluetooth {
					available: true,
					reason: String::new(),
				});
			}
			Internal::Opened(Err(error)) => {
				if !matches!(&self.bluetooth, Bluetooth::Unavailable(reason, _) if *reason == error.detail) {
					log::info(format!("Bluetooth unavailable: {}", error.detail));
					self.emit(Event::Bluetooth {
						available: false,
						reason: error.detail.clone(),
					});
				}
				self.bluetooth = Bluetooth::Unavailable(error.detail, Instant::now() + REOPEN_BLUETOOTH);
			}
			Internal::Find(device, reply) => {
				let fresh = self
					.shared
					.seen
					.lock()
					.unwrap()
					.get(&device)
					.is_some_and(|s| s.at.elapsed() < FRESH);
				if fresh || self.links.is_connected(&device) {
					let _ = reply.send(Ok(()));
				} else if let Bluetooth::Unavailable(reason, _) = &self.bluetooth {
					let _ = reply.send(Err(Error::new(ErrorKind::Unavailable, reason.clone())));
				} else {
					self.searches.push(Search {
						device,
						deadline: Instant::now() + FIND_TIMEOUT,
						reply,
					});
				}
			}
			Internal::Attempted(role, generation, result) => {
				let current = self.roles[role as usize].generation == generation;
				match result {
					Ok((holder, link)) if !current => self.links.release(&link.device, holder),
					Ok((holder, link)) => {
						if self.links.holds(&link.device, holder) {
							self.holders.insert(holder, role);
							self.roles[role as usize].link = Some((holder, link));
							self.connected(role);
						} else {
							self.fail(role, Error::new(ErrorKind::Lost, "The link closed while connecting"));
						}
					}
					Err(error) if current => self.fail(role, error),
					Err(_) => {}
				}
			}
			#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
			Internal::Tcp(generation, event) => {
				let role = Role::Controller;
				if self.roles[role as usize].generation != generation {
					return;
				}
				match event {
					net::TcpEvent::Connected => self.connected(role),
					net::TcpEvent::Button(button) => self.button(button),
					net::TcpEvent::Closed(error) => {
						let connected = self.roles[role as usize].state == ConnectionState::Connected;
						let error = match error {
							None => Error::new(ErrorKind::Closed, "The device closed the connection"),
							Some(e) if connected && e.kind == ErrorKind::Failed => Error::new(ErrorKind::Lost, e.detail),
							Some(e) => e,
						};
						self.fail(role, error);
					}
				}
			}
		}
	}

	fn transport_event(&mut self, event: TransportEvent) {
		match event {
			TransportEvent::Device(ad) => {
				let id = ad.id.clone();
				{
					// An advertisement and its scan response can carry different services; keep all of them.
					let mut seen = self.shared.seen.lock().unwrap();
					let merged = match seen.remove(&id) {
						Some(old) => {
							let mut services = old.ad.services;
							services.extend(ad.services.iter().filter(|s| !services.contains(s)).copied().collect::<Vec<_>>());
							let name = if ad.name.trim().is_empty() { old.ad.name } else { ad.name };
							Advertisement {
								id: id.clone(),
								name,
								rssi: ad.rssi,
								services,
							}
						}
						None => ad,
					};
					seen.insert(
						id.clone(),
						Seen {
							ad: merged,
							at: Instant::now(),
						},
					);
				}
				for search in std::mem::take(&mut self.searches) {
					if search.device == id {
						let _ = search.reply.send(Ok(()));
					} else {
						self.searches.push(search);
					}
				}
			}
			TransportEvent::Disconnected(device) => {
				let lost = self.links.lost(&device);
				for role in Role::ALL {
					let on_device = self.roles[role as usize]
						.link
						.as_ref()
						.is_some_and(|(holder, link)| link.device == device || lost.contains(holder));
					if on_device {
						self.fail(role, Error::new(ErrorKind::Lost, format!("{device} disconnected")));
					}
				}
			}
			TransportEvent::Notification {
				device,
				characteristic,
				value,
			} => self.notification(&device, characteristic, &value),
			TransportEvent::Pairing { device, active } => {
				for client in &mut self.roles {
					if client.device.as_ref().and_then(DeviceRef::bluetooth_id) == Some(device.as_str()) {
						client.pairing = active;
					}
				}
				self.emit(Event::Pairing { device, active });
			}
		}
	}

	fn notification(&mut self, device: &str, characteristic: Uuid, value: &[u8]) {
		let now = self.now_ms();
		for role in Role::ALL {
			let client = &self.roles[role as usize];
			let on_device = client.state == ConnectionState::Connected && client.link.as_ref().is_some_and(|(_, l)| l.device == device);
			if !on_device {
				continue;
			}
			match (role, characteristic) {
				(Role::Trainer, ftms::INDOOR_BIKE_DATA) => {
					if let Some(data) = ftms::IndoorBikeData::parse(value) {
						self.telemetry = Some(TrainerTelemetry::merge(self.telemetry.as_ref(), &data, now));
					}
				}
				(Role::Trainer, ftms::CONTROL_POINT) => {
					if let Some(control) = &self.control {
						control.on_indication(value);
					}
				}
				(Role::PowerMeter, sensors::CYCLING_POWER_MEASUREMENT) => {
					self.meter = sensors::parse_cycling_power(value)
						.map(|w| Reading {
							received_at_ms: now,
							value: w.max(0),
						})
						.or(self.meter);
				}
				(Role::HeartRate, sensors::HEART_RATE_MEASUREMENT) => {
					self.strap = sensors::parse_heart_rate(value)
						.map(|bpm| Reading {
							received_at_ms: now,
							value: bpm,
						})
						.or(self.strap);
				}
				(Role::Controller, obc::BLE_BUTTON_STATE) => {
					for button in obc::parse_button_state(value) {
						self.button(button);
					}
				}
				_ => {}
			}
		}
	}

	fn button(&mut self, button: obc::ButtonState) {
		self.controls.apply(button);
		let shifts = self.controls.take_shifts();
		if shifts != 0 && self.gearbox.shift(shifts) {
			self.gear_event(shifts);
		}
		if let Some(gear) = self.controls.take_gear_set() {
			let before = self.gearbox.gear;
			if self.gearbox.set(gear) {
				self.gear_event(self.gearbox.gear - before);
			}
		}
		for press in self.controls.take_presses() {
			self.emit(Event::Press { button: press });
		}
	}

	#[cfg(target_arch = "wasm32")]
	fn browser_was_suspended(&self) -> bool {
		// Some browser monotonic clocks stop during OS sleep. Wall time also detects that gap.
		Instant::now().duration_since(self.last_tick) > Duration::from_secs(2) || js_sys::Date::now() - self.last_tick_wall > 2_000.0
	}

	fn tick(&mut self) {
		let now = Instant::now();
		#[cfg(target_arch = "wasm32")]
		{
			if self.browser_was_suspended() {
				self.command(Command::Pause);
			}
			self.last_tick = now;
			self.last_tick_wall = js_sys::Date::now();
		}
		if let Bluetooth::Unavailable(_, retry_at) = &self.bluetooth
			&& now >= *retry_at
		{
			self.open_bluetooth();
		}
		// Expire searches and keep scanning only while someone wants it.
		for search in std::mem::take(&mut self.searches) {
			if now > search.deadline {
				let _ = search
					.reply
					.send(Err(Error::new(ErrorKind::NotFound, format!("{} was not found", search.device))));
			} else {
				self.searches.push(search);
			}
		}
		if self.user_scan_until.is_some_and(|until| now > until) {
			self.user_scan_until = None;
		}
		let want_scan = matches!(self.bluetooth, Bluetooth::Ready) && (self.user_scan_until.is_some() || !self.searches.is_empty());
		if want_scan != self.scanning {
			self.scanning = want_scan;
			let change = if want_scan {
				self.transport.start_scan()
			} else {
				self.transport.stop_scan()
			};
			execution::spawn(async move {
				if let Err(error) = change.await {
					log::info(format!("Scan: {error}"));
				}
			});
		}
		self.reconnect(now);
		self.update_mdns();
		self.pace();
	}

	fn reconnect(&mut self, now: Instant) {
		for role in Role::ALL {
			let Some(saved) = self.roles[role as usize].saved.clone() else {
				continue;
			};
			// Bluetooth devices wait for the adapter; network devices wait until mDNS has found them.
			let resolved = match &saved {
				DeviceRef::Bluetooth { .. } if !matches!(self.bluetooth, Bluetooth::Ready) => continue,
				DeviceRef::Network { key, .. } if saved.needs_mdns() => {
					let found = self
						.shared
						.network
						.lock()
						.unwrap()
						.iter()
						.find(|d| matches!(d, DeviceRef::Network { key: k, .. } if k == key))
						.cloned();
					match found {
						Some(device) => device,
						None => continue,
					}
				}
				_ => saved,
			};
			if self.roles[role as usize].auto_attempt_due(self.settings.auto_reconnect, now) {
				self.begin(role, resolved);
			}
		}
	}

	/// Network discovery runs while a device picker wants it, or while a remembered network controller is missing.
	fn update_mdns(&mut self) {
		let controller = &self.roles[Role::Controller as usize];
		let looking = controller.state == ConnectionState::Disconnected
			&& !controller.user_disconnected
			&& self.settings.auto_reconnect
			&& controller.saved.as_ref().is_some_and(DeviceRef::needs_mdns);
		let wanted = self.network_picker || looking;
		#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
		{
			if wanted && self.mdns.is_none() {
				match net::Mdns::start() {
					Ok(mdns) => self.mdns = Some(mdns),
					Err(error) => {
						log::info(format!("Network discovery could not start: {error}"));
						self.network_picker = false;
					}
				}
			} else if !wanted && self.mdns.is_some() {
				self.mdns = None;
			}
			*self.shared.network.lock().unwrap() = self.mdns.as_ref().map(net::Mdns::devices).unwrap_or_default();
		}
		#[cfg(any(not(feature = "network"), target_arch = "wasm32"))]
		let _ = wanted;
	}

	fn fresh_telemetry(&self) -> Option<TrainerTelemetry> {
		let connected = self.roles[Role::Trainer as usize].state == ConnectionState::Connected;
		self.telemetry.filter(|t| connected && t.is_fresh(self.now_ms()))
	}

	fn pace(&mut self) {
		let Some(control) = self.control.clone() else { return };
		let owner = if self.workout.is_some() {
			ControlOwner::Workout
		} else {
			ControlOwner::Road
		};
		control.configure(self.settings.control_mode, owner);
		if control.diagnostics().support == Support::Unsupported {
			control.neutralize();
			return;
		}
		if let Some(watts) = self.workout {
			let now = self.now_ms();
			if self
				.last_workout
				.is_none_or(|(last, at)| last != watts || now.saturating_sub(at) >= 5000)
				&& control.apply(ControlTarget::Power(watts))
			{
				self.last_workout = Some((watts, now));
			}
			return;
		}
		let trainer = self.fresh_telemetry();
		let ride = self.ride.filter(|_| self.settings.resistance_enabled);
		let ratio = if self.settings.virtual_shifting {
			Some(self.external_ratio.unwrap_or(self.gearbox.ratio()))
		} else {
			None
		};
		let tuning = Tuning {
			mode: self.settings.control_mode,
			intensity: self.settings.intensity,
			grade_smoothing_s: self.settings.grade_smoothing_s,
			wheel_circumference_m: self.settings.wheel_circumference_m,
		};
		let now = self.now_ms();
		self.pacer.tick(
			now,
			ride.as_ref(),
			&tuning,
			ratio,
			trainer.and_then(|t| t.cadence_rpm),
			trainer.and_then(|t| t.speed_kmh),
			&mut |target| control.apply(target),
		);
	}

	fn publish(&self) {
		let now = self.now_ms();
		let trainer = self.fresh_telemetry();
		let meter = self
			.meter
			.filter(|r| self.is_connected(Role::PowerMeter) && r.is_fresh(now, Reading::POWER_STALE_MS));
		let strap = self
			.strap
			.filter(|r| self.is_connected(Role::HeartRate) && r.is_fresh(now, Reading::HEART_RATE_STALE_MS));
		let nan = |v: Option<f64>| v.unwrap_or(f64::NAN);
		let diagnostics = self.control.as_ref().map(Control::diagnostics);
		let controller = self.is_connected(Role::Controller);
		let snapshot = Snapshot {
			bluetooth: match self.bluetooth {
				Bluetooth::Opening => 0,
				Bluetooth::Ready => 1,
				Bluetooth::Unavailable(..) => 2,
			},
			scanning: self.scanning as u8,
			network_discovery: {
				#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
				{
					self.mdns.is_some() as u8
				}
				#[cfg(any(not(feature = "network"), target_arch = "wasm32"))]
				0
			},
			trainer_control: diagnostics.as_ref().map_or(0, |d| d.support as u8),
			roles: Role::ALL.map(|r| self.roles[r as usize].status()),
			power_watts: nan(sensors::power(meter.map(|r| r.value), trainer.as_ref()).map(f64::from)),
			cadence_rpm: nan(trainer.and_then(|t| t.cadence_rpm)),
			speed_kmh: nan(trainer.and_then(|t| t.speed_kmh)),
			heart_rate_bpm: nan(sensors::heart_rate(strap.map(|r| r.value), trainer.as_ref()).map(f64::from)),
			gear: self.gearbox.gear,
			gear_ratio: self.external_ratio.unwrap_or(self.gearbox.ratio()),
			steering: if controller { self.controls.steering() } else { 0.0 },
			steering_angle_deg: nan(self.controls.steering_angle().filter(|_| controller)),
			brake: if controller { self.controls.brake() } else { 0.0 },
			requested_grade_percent: nan(diagnostics.as_ref().and_then(|d| d.requested_grade)),
			acknowledged_grade_percent: nan(diagnostics.as_ref().and_then(|d| d.acknowledged_grade)),
		};
		*self.shared.snapshot.lock().unwrap() = snapshot;
		*self.shared.diagnostics.lock().unwrap() = diagnostics;
	}

	fn is_connected(&self, role: Role) -> bool {
		self.roles[role as usize].state == ConnectionState::Connected
	}

	async fn shutdown(&mut self) {
		if let Some(control) = &self.control {
			// The one place the engine waits on the trainer: leave it on a flat road instead of the last hill.
			control.neutralize();
			execution::sleep(NEUTRAL_WAIT_ON_SHUTDOWN).await;
		}
		for role in Role::ALL {
			if let Some(task) = self.roles[role as usize].tcp.take() {
				task.abort();
			}
		}
		if self.scanning {
			let _ = self.transport.stop_scan().await;
		}
		self.links.close_all(Duration::from_secs(3)).await;
		#[cfg(all(feature = "network", not(target_arch = "wasm32")))]
		{
			self.mdns = None;
		}
	}
}

/// The Bluetooth path of one attempt: finds the device (scanning for it if needed), joins or makes its link, checks
/// that it offers the role's service, and subscribes to the role's data.
async fn attempt(internal: &UnboundedSender<Internal>, links: &Arc<Links>, role: Role, id: &str) -> Result<(Holder, Arc<Link>), Error> {
	let (tx, rx) = oneshot::channel();
	let _ = internal.send(Internal::Find(id.to_owned(), tx));
	rx.await.unwrap_or_else(|_| Err(Error::new(ErrorKind::NotFound, "shutting down")))?;
	let (holder, link) = links.acquire(id).await?;
	let (service, characteristic) = role.profile();
	let ready = async {
		if !link.services().contains(&service) {
			link.refresh_services().await?;
		}
		if !link.services().contains(&service) {
			return Err(Error::new(
				ErrorKind::MissingService,
				format!("Device does not offer service {service}"),
			));
		}
		link.subscribe(service, characteristic, links::SUBSCRIBE_TIMEOUT).await
	}
	.await;
	match ready {
		Ok(()) => Ok((holder, link)),
		Err(error) => {
			links.release(id, holder);
			Err(error)
		}
	}
}
