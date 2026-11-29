# Browser verification

The Web Bluetooth backend uses the shared Rust actor rather than a JavaScript implementation of trainer control.

## Automated checks

- Native workspace tests retain FTMS, OpenBikeControl, link sharing, reconnect, SIM/ERG and workout ownership coverage.
- `bun run test:web` checks actual JavaScript browser adapter code against GATT mocks. It covers synchronous chooser invocation, service permissions, unsupported APIs, cancellation, notification offsets, listener teardown, subscription failure, Wasm memory growth during writes, late connection completion and uncancelled GATT work after timeout.
- `bun run build:web` builds the real `wasm32-unknown-unknown` library and generates JavaScript plus TypeScript declarations with wasm-bindgen 0.2.129.
- `bun run test:wasm` executes that compiled Wasm library under Bun with browser API mocks. It tests actual Rust/JS data conversion, connection/notification flow, gear/cadence-dependent ERG, trainer acknowledgements, workout priority/release, capability rejection, controller inputs, role sharing, reconnect, suspension, OS-sleep wall-clock gaps, permissions, disposal and simulation without Bluetooth.
- `bun scripts/check-web-dependencies.mjs` rejects native Bluetooth/socket/discovery libraries in the browser package dependency tree.

These are automated binding and state-machine checks. They do not exercise a browser's Bluetooth stack, device firmware, or OS permissions.

## Latest local result

On 2026-11-29 in the Linux container, 49 Rust tests, 8 JavaScript adapter tests and 8 compiled-Wasm integration tests passed. Native Clippy passed with default and no-default features; Wasm Clippy, formatting, the default-feature shared-engine Wasm build and browser dependency checks passed. The optimized browser package was built and archived. The browser layout was not visually inspected.

## Physical validation still required

For each claimed browser/OS combination, record browser version, OS version, trainer/sensor/controller model and firmware. Use HTTPS or localhost.

1. Select an FTMS trainer with a click, connect and confirm live cadence, speed and power.
2. Check that SIM is the default and only displays active after the trainer acknowledges a command.
3. Select dynamic ERG on a trainer that supports it. Change cadence, gear and grade; confirm changing acknowledged target power and felt load.
4. Exercise a SIM-only or ERG-only trainer and verify an unsupported selection remains inactive with actionable status.
5. Attach a heart-rate sensor and OpenBikeControl controller. Check sensor priority, steering, braking and one shift per press. Test multiple roles on one device.
6. Start a workout target, change terrain and gears, then release it. Confirm exclusive workout ownership and return to road control.
7. Power-cycle a device; verify loss and permission-preserving reconnect. Deliberately disconnect and confirm no unsolicited reconnect.
8. Cancel the chooser, revoke permission and try an unsupported browser. Confirm errors do not silently display a connected or active mode.
9. Hide/resume the tab and suspend/resume the machine. Confirm old controls are cleared and a new host ride is required. Explicitly stop the session and verify listeners/connections are released.

Browser suspension and termination can prevent delivery of a final neutral command. Record this limitation; do not treat tab unload as a reliable trainer stop.

Native CI covers Windows, macOS and Linux builds/tests. Physical native Bluetooth tests and physical browser Bluetooth tests have not been run in this Linux container.
