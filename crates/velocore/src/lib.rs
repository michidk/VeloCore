//! Smart trainers, sensors and controllers for games.
//!
//! The pure modules ([`ftms`], [`sensors`], [`shifting`], [`pacing`], [`obc`]) hold the protocols and the virtual
//! shifting model. The engine runs them against real devices: it connects, reconnects, shares one link per device,
//! controls the trainer and is polled by the game once per frame.

mod engine;
pub mod ftms;
pub mod limits;
pub use openbikecontrol as obc;
pub mod pacing;
pub mod sensors;
pub mod shifting;

#[cfg(not(target_arch = "wasm32"))]
pub use engine::Engine;
pub use engine::fake;
pub use engine::transport;
pub use engine::{
	Backend, ConnectionState, ControlOwner, DeviceRef, Diagnostics, DiscoveredDevice, Error, ErrorKind, Event, Handle, Role, RoleStatus,
	Settings, Snapshot, Support, start,
};
pub use ftms::ControlMode;
pub use pacing::Ride;
pub use shifting::{GearConfig, GearConfigError, GearRange};
use uuid::Uuid;

/// The full UUID of a 16-bit number assigned by the Bluetooth SIG, such as 0x1826 for the Fitness Machine Service.
pub const fn sig(short: u16) -> Uuid {
	Uuid::from_u128(((short as u128) << 96) | 0x0000_0000_0000_1000_8000_0080_5f9b_34fb)
}

#[cfg(test)]
mod tests {
	#[test]
	fn sig_uuid() {
		assert_eq!(super::sig(0x1826).to_string(), "00001826-0000-1000-8000-00805f9b34fb");
	}
}
