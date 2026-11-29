# Reusable trainer control

VeloCore owns hardware and trainer control for any host. OpenBikeControl's pure codec and input state move to an independent `openbikecontrol` crate. The engine retains transport integration using btleplug, Tokio, mdns-sd and socket2. These maintained crates already provide Bluetooth, scheduling, discovery and sockets; custom code covers FTMS and OpenBikeControl wire formats and road physics.

Both modes calculate virtual road power from measured crank cadence, the selected ratio, wheel circumference, rider mass, grade, rolling resistance and drag. SIM solves for equivalent slope at measured trainer speed, subtracting the rolling and aerodynamic force already applied by FTMS. ERG sends this same power with opcode 0x05, quantized to the trainer's Supported Power Range. Missing ERG cadence requests minimum load rather than holding an uphill target. SIM remains the default.

A host-provided workout power target exclusively owns control while present. Road pacing continues only after the host clears it. Workouts use ERG capability checks too. No workout scheduler, file format or workout UI is introduced. Diagnostics distinguish selected mode, effective mode, acknowledged active mode and control owner. Unsupported modes never fall back silently, and existing load is neutralized before reporting them inactive.

GearConfig is an immutable validated list of 1 to 64 finite ratios between 0.1 and 100, strictly increasing, plus a one-based starting gear. Reconfiguring starts at that gear; unrelated settings changes preserve current gear. Hosts own persistence. The C interface validates gear JSON before accepting it. The ABI is bumped to 2 because settings byte 3 now selects SIM or ERG instead of a preset.

VoxVelo offers mode selection, ratio-list editing, starting gear and live acceptance/capability feedback. Existing preset configurations migrate to explicit lists. Minecraft bike gears remain game physics; the adapter uses VeloCore's configured gear ratio for hardware load instead of overriding it with a fixed twelve-gear table.

Verification covers power equivalence, changing cadence/gears/terrain, invalid configuration, unsupported capabilities, trainer range quantization, acknowledgements/timeouts, mode transitions, workout priority/release and stopping. Rust and C examples demonstrate host use. Physical hardware and in-game layout require separate manual checks.

# Implementation sequence

- [x] Extract OpenBikeControl and implement validated gears and shared road power.
- [x] Add FTMS power capabilities, dynamic ERG pacing and exclusive workout ownership.
- [x] Update ABI, examples, documentation and native verification.
- [x] Integrate configuration and settings into VoxVelo, run required builds, update the existing PR.

# Platform requirements

VeloCore must support native Windows, macOS and Linux hosts and browser WebAssembly (`wasm32-unknown-unknown`). Browser support means connecting to real trainers, heart-rate sensors and OpenBikeControl BLE controllers through Web Bluetooth, including notifications, capability discovery, SIM, dynamic ERG and workout handover. A protocol-only Wasm build does not satisfy this requirement.

## Architecture

Keep one shared engine and shared protocol/control behavior. Use target-specific transport and execution adapters. Native hosts retain btleplug and Tokio. Browser hosts use Web Bluetooth through maintained wasm-bindgen, web-sys and wasm-bindgen-futures bindings, browser timers and local task spawning. Evaluate higher-level maintained Bluetooth crates before writing an adapter; require support for the actual FTMS indication/write workflow and explicit device authorization.

The portable layer must not depend on sockets, mDNS, a multithreaded runtime, OS threads or unconditional Send/Sync bounds. Native task and transport bounds remain appropriate on native targets; browser futures and JS objects stay on their browser thread. Preserve the existing single-owner engine rather than implementing a second browser trainer controller. Isolate spawning, timers and monotonic time behind a small execution module. Target-gate native dependencies and runtime construction. Keep the independent OpenBikeControl codec reusable on both targets.

Provide browser bindings in a separate `velocore-web` crate. The C ABI and native CLI remain native entry points. Browser hosts receive async connect/disconnect methods, snapshot/status access and the same gear, road, mode and workout controls. The API must distinguish selecting an authorized device from connecting it. Call requestDevice synchronously in the host's click handler before yielding, then pass the selected device into the engine; placing the chooser request on the actor queue can lose transient user activation. Request all required service permissions, serialize GATT operations per device and retain notification listeners until disconnect or disposal.

## Browser constraints and behavior

Web Bluetooth requires a secure context, browser/OS support and user permission. Report unsupported browser, permission cancellation, unavailable Bluetooth and missing service access as actionable host-translatable outcomes. Check actual API availability at runtime; do not promise every browser or platform combination supports Bluetooth. Previously authorized device enumeration is an optional capability, not an assumption. Reconnection only uses existing permissions and never opens an unsolicited chooser. Browser device IDs are scoped identifiers, not portable MAC addresses.

Ordinary browser pages cannot use raw OpenBikeControl TCP or mDNS. Expose these capabilities as unavailable on web. A WebSocket bridge would need a separately specified gateway and is outside the initial browser backend. OpenBikeControl over BLE remains in scope. Do not claim a WebSocket can directly replace a TCP connection to existing devices.

Expose browser suspension and stale telemetry to hosts. On resume, discard stale control work and revalidate the connection and sensor freshness before resuming load. Best-effort minimum load and disconnect belong in explicit stop/dispose paths. Browser suspension, tab termination and unload cannot guarantee delivery of a final trainer command; document that physical-device limitation.

## Alternatives

A Wasm wrapper around only the physics would compile but would leave hardware control duplicated in each host, contrary to the reusable rig requirement. A second engine implemented in JavaScript would duplicate ownership, retries and capability logic. A shared Rust engine with target-specific execution and transport adapters is the chosen approach because it keeps those behaviors consistent.

## Acceptance and implementation sequence

1. Separate native dependency features and execution assumptions while preserving existing native behavior and C ABI.
2. Compile the shared engine and OpenBikeControl for wasm32-unknown-unknown; check that native dependencies are absent from the browser dependency graph.
3. Add browser device authorization, the Web Bluetooth adapter and browser bindings with explicit unsupported-capability reporting.
4. Add a minimal browser example for connecting a trainer and heart-rate sensor, editing gears, selecting SIM/ERG and releasing workout ownership. Keep the native Rust and C examples.
5. Run shared behavior tests on native and browser targets, including cancellation, disconnect, notification teardown, command acknowledgements and stale telemetry. Add native Windows/macOS/Linux and Wasm build checks to CI. Browser mocks validate API contracts; physical BLE tests remain separate.
6. Verify real FTMS and heart-rate devices in a supported browser, and native hardware on each claimed platform. Record browser/OS/device combinations and distinguish compiled, automated-tested and hardware-verified support.

Mobile native bindings, a network bridge, broad browser support workarounds and a workout scheduler are separate scope. Browser support is a required completion criterion for VeloCore, not an optional future enhancement. The browser backend now implements this requirement through the shared engine; physical browser/OS/device verification remains outstanding. See browser-verification.md for the automated checks and hardware procedure.
