//! The Fitness Machine Control Point of one connected trainer: takes control, then sends simulation parameters.
//! Entirely optional; if the trainer lacks the feature or anything fails, riding is unaffected.
//!
//! Calls never block. One command is in flight at a time and a newer target replaces a queued older one, so a slow
//! trainer is never flooded. A command only counts once the trainer acknowledged it through an indication; a
//! successful GATT write alone does not mean the trainer accepted anything.

use super::execution::Shared as Arc;
use std::sync::Mutex;
use std::time::Duration;

use super::execution::Instant;
use serde::Serialize;
use tokio::sync::oneshot;

use super::links::Link;
use super::log;
use crate::ftms::{self, Capabilities, ControlMode, ControlTarget, PowerRange};

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Support {
	Initialising = 1,
	Unsupported = 2,
	Supported = 3,
}

/// What the trainer debug display shows. Transport writes and FTMS acknowledgements are deliberately separate.
#[derive(Debug, Clone, Serialize)]
pub struct Diagnostics {
	pub selected_mode: ControlMode,
	pub effective_mode: ControlMode,
	pub active_mode: Option<ControlMode>,
	pub owner: ControlOwner,
	pub capabilities: Capabilities,
	pub power_range: Option<PowerRange>,
	pub requested_power: Option<f64>,
	pub acknowledged_power: Option<i16>,
	pub support: Support,
	pub status: String,
	pub response: String,
	pub error: String,
	pub packet: String,
	pub requested_grade: Option<f64>,
	pub written_grade: Option<f64>,
	pub acknowledged_grade: Option<f64>,
	pub writes: u32,
	pub acknowledgements: u32,
	pub controlling: bool,
	pub indications_ready: bool,
}

/// A workout target exclusively overrides virtual road control until the host clears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlOwner {
	Road,
	Workout,
}

struct State {
	diagnostics: Diagnostics,
	pending: Option<(u8, oneshot::Sender<u8>)>,
	queued: Option<ControlTarget>,
	busy: bool,
	retry_at: Option<Instant>,
	/// Whether a failure was logged since the last success; a trainer that keeps refusing would otherwise flood the log.
	failure_logged: bool,
	last_mode: Option<ControlMode>,
	last_written_mode: Option<ControlMode>,
	neutral_queued: bool,
	revision: u64,
}

#[derive(Clone)]
pub struct Control {
	link: Arc<Link>,
	state: Arc<Mutex<State>>,
}

impl Control {
	pub fn new(link: Arc<Link>) -> Self {
		let diagnostics = Diagnostics {
			selected_mode: ControlMode::Sim,
			effective_mode: ControlMode::Sim,
			active_mode: None,
			owner: ControlOwner::Road,
			capabilities: Capabilities::default(),
			power_range: None,
			requested_power: None,
			acknowledged_power: None,
			support: Support::Initialising,
			status: "Initialising".into(),
			response: "No response yet".into(),
			error: String::new(),
			packet: String::new(),
			requested_grade: None,
			written_grade: None,
			acknowledged_grade: None,
			writes: 0,
			acknowledgements: 0,
			controlling: false,
			indications_ready: false,
		};
		Control {
			link,
			state: Arc::new(Mutex::new(State {
				diagnostics,
				pending: None,
				queued: None,
				busy: false,
				retry_at: None,
				failure_logged: false,
				last_mode: None,
				last_written_mode: None,
				neutral_queued: false,
				revision: 0,
			})),
		}
	}

	pub fn diagnostics(&self) -> Diagnostics {
		self.state.lock().unwrap().diagnostics.clone()
	}

	/// Listens for control point answers, then reads which features the trainer offers, one after the other.
	pub async fn initialise(self) {
		// The Control Point is write plus indicate by definition, so indications are asked for outright.
		let indications = self
			.link
			.subscribe(ftms::SERVICE, ftms::CONTROL_POINT, super::links::SUBSCRIBE_TIMEOUT)
			.await;
		{
			let mut s = self.state.lock().unwrap();
			s.diagnostics.indications_ready = indications.is_ok();
			if let Err(error) = &indications {
				s.diagnostics.status = "Indication subscription failed".into();
				s.diagnostics.error = error.to_string();
				log::info(format!("Could not subscribe to trainer control answers: {error}"));
			}
		}
		let feature = self.link.read(ftms::SERVICE, ftms::FEATURE).await;
		let capabilities = feature.as_deref().ok().and_then(Capabilities::parse);
		let power_range = if capabilities.is_some_and(|c| c.target_power) {
			self.link
				.read(ftms::SERVICE, ftms::SUPPORTED_POWER_RANGE)
				.await
				.ok()
				.and_then(|b| PowerRange::parse(&b))
		} else {
			None
		};
		let mut s = self.state.lock().unwrap();
		s.diagnostics.capabilities = capabilities.unwrap_or_default();
		s.diagnostics.power_range = power_range;
		s.diagnostics.support = Support::Supported;
		Self::update_support(&mut s);
	}

	fn supported(s: &State, mode: ControlMode) -> bool {
		s.diagnostics.indications_ready
			&& match mode {
				ControlMode::Sim => s.diagnostics.capabilities.simulation,
				ControlMode::Erg => s.diagnostics.capabilities.target_power && s.diagnostics.power_range.is_some(),
			}
	}

	fn update_support(s: &mut State) {
		if s.diagnostics.support == Support::Initialising {
			return;
		}
		s.diagnostics.support = if Self::supported(s, s.diagnostics.effective_mode) {
			Support::Supported
		} else {
			Support::Unsupported
		};
		if s.diagnostics.support == Support::Unsupported {
			s.diagnostics.active_mode = None;
			s.diagnostics.status = "Selected mode unavailable; choose a supported mode or another trainer".into();
		}
	}

	/// Changes ownership and mode without claiming activation before an acknowledged command.
	pub fn configure(&self, selected: ControlMode, owner: ControlOwner) {
		let effective = if owner == ControlOwner::Workout {
			ControlMode::Erg
		} else {
			selected
		};
		let mut s = self.state.lock().unwrap();
		let changed = s.diagnostics.effective_mode != effective || s.diagnostics.owner != owner;
		s.diagnostics.selected_mode = selected;
		s.diagnostics.effective_mode = effective;
		s.diagnostics.owner = owner;
		if changed {
			s.revision += 1;
			if !s.neutral_queued {
				s.queued = None;
			}
			s.diagnostics.active_mode = None;
			s.diagnostics.acknowledged_grade = None;
			s.diagnostics.acknowledged_power = None;
		}
		Self::update_support(&mut s);
	}

	/// Queues a target; false means unsupported, initialising or waiting to retry.
	pub fn apply(&self, target: ControlTarget) -> bool {
		let mut s = self.state.lock().unwrap();
		match target {
			ControlTarget::Simulation(t) => s.diagnostics.requested_grade = Some(t.grade_percent),
			ControlTarget::Power(w) => s.diagnostics.requested_power = Some(w),
		}
		if s.diagnostics.support == Support::Initialising
			|| !Self::supported(&s, target.mode())
			|| target.mode() != s.diagnostics.effective_mode
			|| s.retry_at.is_some_and(|at| Instant::now() < at)
		{
			return false;
		}
		s.neutral_queued = false;
		s.queued = Some(target);
		if !s.busy {
			s.busy = true;
			super::execution::spawn(self.clone().pump());
		}
		true
	}

	/// Invalidates commands computed before a host suspension, then requests minimum load.
	pub fn pause(&self) {
		{
			let mut state = self.state.lock().unwrap();
			state.revision += 1;
			state.queued = None;
			state.neutral_queued = false;
			state.diagnostics.active_mode = None;
		}
		self.neutralize();
	}

	/// Neutralizes the last mode, including after selecting an unsupported replacement.
	pub fn neutralize(&self) {
		let mut s = self.state.lock().unwrap();
		if s.neutral_queued || s.retry_at.is_some_and(|at| Instant::now() < at) {
			return;
		}
		let Some(mode) = s.last_written_mode.filter(|m| Self::supported(&s, *m)).or(s.last_mode) else {
			return;
		};
		if !Self::supported(&s, mode) {
			return;
		}
		s.neutral_queued = true;
		s.queued = Some(ControlTarget::neutral(mode));
		if !s.busy {
			s.busy = true;
			super::execution::spawn(self.clone().pump());
		}
	}

	/// Sends queued targets until none is left, or a failure starts the cooldown.
	async fn pump(self) {
		loop {
			let next = {
				let mut s = self.state.lock().unwrap();
				match s.queued.take() {
					Some(target) => (target, s.revision),
					None => {
						s.busy = false;
						return;
					}
				}
			};
			if !self.send(next.0, next.1).await {
				let mut s = self.state.lock().unwrap();
				s.diagnostics.controlling = false;
				s.diagnostics.active_mode = None;
				s.neutral_queued = false;
				s.retry_at = Some(Instant::now() + RETRY_AFTER_FAILURE);
				s.queued = None;
				s.busy = false;
				return;
			}
		}
	}

	async fn send(&self, target: ControlTarget, revision: u64) -> bool {
		let controlling = self.state.lock().unwrap().diagnostics.controlling;
		if !controlling {
			let ok = self.command(ftms::OP_REQUEST_CONTROL, vec![ftms::OP_REQUEST_CONTROL]).await
				&& self.command(ftms::OP_START, vec![ftms::OP_START]).await;
			self.state.lock().unwrap().diagnostics.controlling = ok;
			if !ok {
				return false;
			}
		}
		if self.state.lock().unwrap().revision != revision {
			return true;
		}
		let bytes = match target {
			ControlTarget::Simulation(t) => ftms::encode_simulation(t).to_vec(),
			ControlTarget::Power(watts) => {
				let range = self.state.lock().unwrap().diagnostics.power_range;
				let Some(range) = range else { return false };
				ftms::encode_power(range.quantize(watts)).to_vec()
			}
		};
		self.state.lock().unwrap().last_written_mode = Some(target.mode());
		if !self.command(bytes[0], bytes.clone()).await {
			return false;
		}
		let mut s = self.state.lock().unwrap();
		s.last_mode = Some(target.mode());
		let current_revision = s.revision;
		let d = &mut s.diagnostics;
		if revision == current_revision && target.mode() == d.effective_mode && d.support == Support::Supported {
			d.active_mode = Some(target.mode());
			match target {
				ControlTarget::Simulation(_) => {
					d.acknowledged_grade = Some(ftms::decode_simulation(&bytes.try_into().unwrap()).grade_percent);
					d.acknowledged_power = None;
				}
				ControlTarget::Power(_) => {
					d.acknowledged_power = Some(i16::from_le_bytes([bytes[1], bytes[2]]));
					d.acknowledged_grade = None;
				}
			}
			d.status = "Target acknowledged".into();
		}
		d.acknowledgements += 1;
		d.error.clear();
		s.failure_logged = false;
		true
	}

	/// Writes a command and waits for the trainer's matching answer.
	async fn command(&self, op: u8, bytes: Vec<u8>) -> bool {
		let (tx, rx) = oneshot::channel();
		{
			let mut s = self.state.lock().unwrap();
			s.pending = Some((op, tx));
			s.diagnostics.packet = bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
			s.diagnostics.status = format!("Writing 0x{op:02X}");
		}
		let written = self.link.write(ftms::SERVICE, ftms::CONTROL_POINT, bytes.clone(), true).await;
		let answer = match written {
			Err(error) => Err(("Bluetooth write failed", error.to_string())),
			Ok(()) => {
				{
					let mut s = self.state.lock().unwrap();
					s.diagnostics.status = format!("Waiting for 0x{op:02X} response");
					if op == ftms::OP_SET_SIMULATION || op == ftms::OP_SET_POWER {
						if let Ok(sim) = <[u8; 7]>::try_from(bytes.as_slice()) {
							s.diagnostics.written_grade = Some(ftms::decode_simulation(&sim).grade_percent);
						}
						s.diagnostics.writes += 1;
					}
				}
				match super::execution::timeout(RESPONSE_TIMEOUT, rx).await {
					Ok(Ok(ftms::RESULT_SUCCESS)) => Ok(()),
					Ok(Ok(result)) => Err((
						"Trainer refused command",
						format!("0x{op:02X}: {} (0x{result:02X})", ftms::result_name(result)),
					)),
					_ => Err((
						"FTMS response timed out",
						format!("No acknowledgement for 0x{op:02X}; acceptance unknown"),
					)),
				}
			}
		};
		let mut s = self.state.lock().unwrap();
		if s.pending.as_ref().is_some_and(|(pending, _)| *pending == op) {
			s.pending = None;
		}
		match answer {
			Ok(()) => true,
			Err((status, error)) => {
				if !s.failure_logged {
					s.failure_logged = true;
					log::info(format!("Trainer control failed: {error}"));
				}
				s.diagnostics.status = status.into();
				s.diagnostics.error = error;
				false
			}
		}
	}

	/// Handles a control point indication.
	pub fn on_indication(&self, data: &[u8]) {
		let Some((op, result)) = ftms::parse_response(data) else { return };
		let mut s = self.state.lock().unwrap();
		s.diagnostics.response = format!("80 {op:02X} {result:02X}: {}", ftms::result_name(result));
		if result == 0x02 {
			match op {
				ftms::OP_SET_POWER => s.diagnostics.capabilities.target_power = false,
				ftms::OP_SET_SIMULATION => s.diagnostics.capabilities.simulation = false,
				_ => {}
			}
			Self::update_support(&mut s);
		}
		if result == ftms::RESULT_CONTROL_NOT_PERMITTED {
			// Lost control, for example to another app: ask again with the next command.
			s.diagnostics.controlling = false;
		}
		if s.pending.as_ref().is_some_and(|(pending, _)| *pending == op) {
			let (_, tx) = s.pending.take().unwrap();
			let _ = tx.send(result);
		}
	}
}
