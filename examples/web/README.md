# VeloCore browser example

Build from the workspace root with `bun run build:web`. The `pkg` directory contains the generated JavaScript module, TypeScript declarations, Wasm binary and browser adapter snippets.

Serve this directory through HTTPS or localhost with a static web server. Preserve the `pkg` directory structure. A server should serve `.wasm` as `application/wasm`.

Choose simulated devices to try the complete Rust engine without Bluetooth. Otherwise use a browser and OS that support Web Bluetooth, start a session, then select each device with its Connect button. Device selection needs the user's click and permission.

Apply custom gear ratios and a starting gear, select SIM or dynamic ERG, and press Ride. The status display distinguishes the selected mode from the mode the trainer has acknowledged. Unsupported modes remain inactive. Workout targets own the trainer until released.

Hidden tabs and long scheduling or OS-sleep gaps clear road, workout and controller state. Press Ride to resume. Stop the session before closing the page so it can attempt minimum load and release connections. Browser termination and suspension cannot guarantee a final trainer command reaches hardware.

Saved settings and device references belong to this example's localStorage. Reconnect saved devices only uses existing browser permissions. Browser device identifiers are scoped to this origin. Raw TCP and mDNS are unavailable; OpenBikeControl BLE is supported.

Automated tests use mock browser devices. Physical Bluetooth and browser/OS combinations still require hardware validation.
