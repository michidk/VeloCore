# openbikecontrol

Pure OpenBikeControl encoding, stream decoding and controller input state. No socket, Bluetooth or runtime dependency.
The module documentation links the protocol. VeloCore composes this crate with its BLE and TCP transports.

```rust
use openbikecontrol::{parse_button_state, Controls, BUTTON_SHIFT_UP};
let mut controls = Controls::default();
for state in parse_button_state(&[1, BUTTON_SHIFT_UP, 1]) { controls.apply(state); }
assert_eq!(controls.take_shifts(), 1);
```

Run `cargo test -p openbikecontrol` independently. MIT, under the workspace LICENSE.
