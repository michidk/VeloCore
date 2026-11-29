# VeloCore

Smart trainers, sensors and controllers for native games, mods and browser games. A shared Rust engine connects to the rider's hardware and hands
the game simple per-frame readings, so every mod does not have to reimplement Bluetooth, FTMS and virtual shifting.

It came out of [VoxVelo](https://github.com/michidk/VoxVelo), the Minecraft cycling mods, and is meant for mods of
any game whose mod loader can call a C library: Java through FFM, C# through P/Invoke, C++, Rust, Python and so on.

## What it does

- **Smart trainers (FTMS).** Reads power, cadence and speed, takes control of the trainer and sends the game's terrain as
  simulated grade and rolling resistance. Commands are paced, never flood a slow trainer, and only count once the
  trainer acknowledges them. On exit the trainer goes back to a flat road.
- **Virtual shifting.** A validated list of ratios, easiest to hardest, and a starting gear. SIM is the default and
  converts cadence-derived road power into equivalent FTMS slope at measured trainer speed, accounting for the trainer's
  own rolling and aerodynamic load. Dynamic ERG sends the same road power directly as FTMS target power, updating with
  cadence, gear and terrain. This is separate from structured workout ERG.
- **Power meters and heart rate straps.** A fresh power meter wins over the trainer's own power, and a plausible strap
  reading wins over the heart rate the trainer relays.
- **OpenBikeControl controllers** over Bluetooth or the network, found through mDNS. Steering, brake, shift buttons,
  menu buttons and custom actions.
- **Connections that look after themselves.** One shared link per device even when it plays several roles, background
  reconnects with growing delays, no reconnect after a deliberate disconnect, and pairing failures left to the player.
- **Simulated devices** to try a game or run tests without hardware.

It does not cover ANT+, proprietary trainer protocols such as Zwift Click or Tacx FE-C over BLE, a structured workout scheduler,
FIT export, or native mobile bindings. Settings storage, translations and all UI stay in the game mod.

## Using it from a game

Releases ship `velocore.dll`, `libvelocore.so` or `libvelocore.dylib` for x86-64 and ARM64 with the header
`include/velocore.h`. The whole interface is in that header. Each frame the game:

1. passes what the ridden vehicle feels with `vc_set_ride`, or null when nothing is ridden;
2. reads a `VcSnapshot` with power, cadence, heart rate, gear, steering and brake;
3. drains events, such as connection changes, gear changes and controller button presses, as JSON with `vc_next_event`.

Device lists, events and devices to connect to cross as JSON; the per-frame readings are a plain struct where missing
values are NaN. `examples/c/demo.c` rides a simulated trainer and is the shortest complete example:

```c
VcEngineOptions options;
VcEngine *engine = NULL;
VcStatus status = vc_options_init(&options, sizeof options);
if (status == VC_OK) status = vc_create(&options, &engine);
if (status != VC_OK) { /* report vc_status_message(status) */ return 1; }

VcRide ride;
VcSnapshot snapshot;
status = vc_ride_init(&ride, sizeof ride);
if (status == VC_OK) status = vc_snapshot_init(&snapshot, sizeof snapshot);
ride.gradient = 0.06;
if (status == VC_OK) status = vc_set_ride(engine, &ride);
if (status == VC_OK) status = vc_snapshot(engine, &snapshot);
/* Check status before reading snapshot; connect devices and drain events as in the demo. */
vc_destroy(&engine);
```

The [C API contract](docs/c-api.md) defines status codes, ownership, threading, structure versioning and JSON schemas.
All fallible calls return `VcStatus`; command success means submission, while snapshots/events/diagnostics report hardware results.

The game stores the device JSON of each role in its own config and hands it back with `vc_remember` on the next
start, so devices reconnect in the background. It also translates the error codes in `VcRoleStatus` for the player.

Rust projects can depend on the `velocore` crate directly and use `Engine` without the C layer.

## Browser games and WebAssembly

`velocore-web` runs the same Rust engine on `wasm32-unknown-unknown`, using Web Bluetooth for FTMS trainers,
heart-rate sensors, power meters and OpenBikeControl BLE controllers. It uses local browser tasks and timers;
the native library retains btleplug and Tokio. Browser bindings do not load native sockets, mDNS or Bluetooth dependencies.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
bun run build:web
bun run test:web
bun run test:wasm
```

Build output goes in `examples/web/pkg`. Serve `examples/web` from HTTPS or localhost to try the included page.
The release web archive contains that page, JavaScript bindings, TypeScript declarations, Wasm and third-party licenses.
No JavaScript framework or package dependency is required. Rust browser games can use `BrowserTrainer::handle()`
for the typed Rust API, or compose the exported `WebTransport` with `velocore::start` directly.

```js
import init, { VeloCore, capabilities } from './pkg/velocore_web.js';
await init();
const rig = new VeloCore(false); // true runs simulated devices
connectButton.onclick = async () => {
    // Call before the first await: the browser requires the click's user activation.
    const device = await rig.requestDevice(0); // 0 trainer, 1 power, 2 heart rate, 3 controller
    await rig.connect(0, device);
};
rig.setGears(new Float64Array([0.8, 1.3, 2, 3.2]), 2);
rig.setMode('sim'); // or 'erg', which remains inactive until the trainer supports and acknowledges it
rig.setRide({ gradient: 0.03, rolling_resistance: 0.004, slope_scale: 1, mass_kg: 85, drag_area_m2: 0.3 });
// Each frame: rig.snapshot(); rig.diagnostics(); drain rig.pollEvent() until undefined.
// Workouts: rig.setWorkoutPower(200); rig.setWorkoutPower(undefined) releases ownership.
// On explicit stop: await rig.dispose(); rig.free();
```

`capabilities()` reports secure-context, Web Bluetooth and previously authorized device enumeration support.
Web Bluetooth availability depends on browser and OS; it is not available in every browser. Device selection requires
user permission. `restoreDevices()` enumerates existing permissions when supported, without opening a chooser.
Hosts persist returned DeviceRef objects and explicitly reconnect their saved roles after restoration. Browser device
IDs are scoped to the origin and cannot be transferred from native configuration. `devices()` lists authorized devices;
it does not perform unrestricted background scanning. Connection completion and trainer-control activation are distinct:
inspect diagnostics for acknowledged mode and actionable status.

`connect` and `disconnect` return promises for role state changes. New operations supersede pending operations for that
role. Errors expose numeric `code` values matching the C header; chooser cancellation is 18, missing permission is 17,
and unavailable transport features are 16. Detailed connection failures also appear in role events.

Browser pages cannot use raw TCP or mDNS. OpenBikeControl network devices require a separately deployed bridge and are
outside this backend. BLE controllers work directly. Tab visibility changes and scheduling or wall-clock gaps over two seconds pause
road/workout control and invalidate sensor state; hosts must submit a new ride to resume. `dispose()` attempts minimum
load before disconnecting and removes event listeners. Tab termination, OS suspension or unload cannot guarantee delivery
of a final trainer command. Reconnection never opens an unsolicited permission chooser.

Automated validation executes the compiled Wasm engine with mocked browser GATT objects under Bun. This covers bindings,
protocol flow and lifecycle, but does not establish physical-device or browser/OS hardware compatibility. Native Windows,
macOS and Linux have CI build/test jobs; browser compilation and mock integration have a separate job. Physical hardware
verification is still required on each supported browser/OS combination.

## Control ownership and configuration

`Settings::control_mode` selects `ControlMode::Sim` or `ControlMode::Erg`. The engine reads the trainer's FTMS feature
bits before accepting either mode. ERG additionally requires a valid Supported Power Range, whose minimum, maximum and
increment constrain outgoing targets. Missing or stale cadence requests minimum ERG load. SIM requires positive measured
trainer speed to solve equivalent slope; otherwise plain terrain simulation remains in effect.

`Handle::set_workout_power(Some(watts))` gives a host's workout exclusive control, even when no vehicle is ridden.
Gear, cadence and terrain updates cannot overwrite it. `None` releases ownership and resumes virtual road control,
or minimum load if no vehicle is ridden. A workout requires ERG capability regardless of the saved road mode.
The library provides ownership and target delivery; hosts implement workout scheduling and persistence.

Inspect `Diagnostics` or `vc_diagnostics`: `selected_mode` is the saved road choice, `effective_mode` accounts for a
workout, `active_mode` is set only after an acknowledged target, and `owner` is `road` or `workout`. Unsupported modes
stay inactive, never silently switch, and neutralize any previous load. Hosts must translate this state into actionable
feedback. A neutral target still obeys the trainer's power minimum; it cannot promise zero watts on hardware with a
positive minimum. Shutdown attempts neutralization before disconnecting. A timeout cannot guarantee hardware acceptance.

```rust
use velocore::{ControlMode, GearConfig, Settings};
let gears = GearConfig::new(vec![0.8, 1.2, 1.8, 2.6, 3.8], 3).unwrap();
```

Pass `gears` to `set_gears` and `Settings { control_mode: ControlMode::Erg, ..Settings::default() }` to `set_settings`.
A gear list has 1 to 64 finite, strictly increasing values in 0.1..100. The starting gear is one-based.
Changing the configuration selects its starting gear; resending an identical configuration preserves the rider's gear.
The C API accepts `{"ratios":[0.8,1.2,1.8,2.6,3.8],"starting_gear":3}` through `vc_set_gears_json`; C hosts can pass an array through typed `vc_set_gears`. Invalid input returns `VC_INVALID_ARGUMENT`.
`VcSettings.control_mode` uses `VC_MODE_SIM` or `VC_MODE_ERG`. `vc_set_workout_power` clears ownership with NaN.
ABI 4 adds explicit statuses and versioned, ABI-owned structures. Snapshots are 136 bytes including an 8-byte header. Initialize structures with the supplied functions and use the matching header; ABI 3 hosts must migrate.

`cargo run -p velocore --example virtual_road --no-default-features` demonstrates custom gears, dynamic ERG and workout
handover against simulated devices. `examples/c/demo.c` demonstrates the C ABI and custom ratios.

## Crate boundaries

- `openbikecontrol` has the transport-independent codec and controller state. It depends only on `uuid`, so other
  applications can use it without Bluetooth, Tokio or VeloCore's engine.
- `velocore` has pure FTMS, sensor and road-load modules and an engine with an injectable `Transport` trait.
  `ble` and `network` features compose maintained btleplug, Tokio, mdns-sd and socket2 implementations.
- `velocore-web` owns browser authorization, GATT object/listener lifetimes and the JavaScript/Wasm boundary.
- `velocore-ffi` owns native memory and the C boundary. `velocore-cli` is a host of the public Rust API.

Game settings, translations, vehicle physics and UI stay in hosts. No Minecraft types or host file storage enter these crates.

## Trying hardware without a game

```sh
cargo run -p velocore-cli -- scan
cargo run -p velocore-cli -- ride --trainer <id> --heart <id> --grade 4
cargo run -p velocore-cli -- ride --simulated --trainer trainer --controller controller
```

While riding, `+` and `-` shift and `g <percent>` changes the road grade.

## Building

```sh
cargo test --workspace
cargo build --release -p velocore-ffi
```

Linux needs the D-Bus development files (`libdbus-1-dev` and `pkg-config` on Debian and Ubuntu). Without them, build
with `--no-default-features --features network` to get everything except the Bluetooth backend.

Releases are tag-driven: pushing `v<version>` builds every platform and publishes the archives. Run
`bun scripts/licenses.mjs` after changing dependencies to refresh `THIRD-PARTY.txt`.

## License

MIT
