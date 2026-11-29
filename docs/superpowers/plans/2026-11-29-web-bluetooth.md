# Browser Bluetooth Implementation Plan

**Goal:** Run the same trainer-control engine on Windows, macOS, Linux and browser Wasm, with real Web Bluetooth I/O.

**Architecture:** Preserve the single-owner actor and protocols. Add a small execution adapter and a separate browser binding/transport crate. Native entry points retain their C ABI and Tokio runtime.

**Tech Stack:** Rust, Tokio channels, wasm-bindgen, js-sys, gloo-timers and web-time. A thin JavaScript module owns browser GATT objects and event listeners.

**Spec:** ../../control-design.md, Platform requirements.

## Constraints and review focus

- Browser futures and JS objects must not require Send/Sync; native futures must retain these bounds.
- Invoke requestDevice before the first asynchronous yield in a host click handler.
- Keep GATT operations serialized and listeners alive only as long as needed.
- Browser suspension must invalidate stale targets and telemetry; final unload writes cannot be guaranteed.
- No sockets or mDNS dependencies on Wasm; report browser and permission limitations explicitly.

## Tasks

- [x] Add `engine/execution.rs`: native Tokio spawning/time, browser local spawning/timers/monotonic time; use it in actor, control, links and fake backend. Target-gate runtime, native dependencies and futures bounds. Verify native tests and Wasm shared-engine compilation.
- [x] Add `crates/velocore-web`: Web Bluetooth authorization separate from engine connection, device registry, service/characteristic access, notification/disconnect listeners, error codes, public JS API and disposal. Reuse shared capability checks and control ownership. Verify real binding calls against mocked browser devices.
- [x] Add browser example with trainer/heart-rate/controller connection, gears, mode, road/workout controls and support/error display. Add Wasm CI and distribution packaging while preserving native matrix.
- [x] Test mode acknowledgement, dynamic ERG, custom gears, workout release, unavailable APIs, chooser cancellation, disconnect/reconnect and listener cleanup. Run format, Clippy, native tests, Wasm build and JS/Wasm tests. Document precise hardware/platform verification limits.

## Execution notes

User approved implementation with “build it”. Execute inline without another approval gate. VeloCore has no remote, so no pull is possible and no publication is attempted. Rust LSP initialization failed as in the previous work; use compiler validation. Avoid concurrent Cargo builds and keep the shared target directory.


## Review decisions

- Retain a JavaScript GATT queue through actual Promise completion because cancelling a Rust future does not cancel browser I/O. Invalidate the connection generation on timeout or disconnect, and check it before delayed operations can write.
- Copy borrowed Wasm write buffers synchronously before queuing or awaiting browser calls. A regression test grows Wasm memory before the write continues.
- Disconnect a connection that finishes after cancellation or disposal. Tests exercise late completion after a shortened deadline.
- Cache the disposal Promise and detach visibility/notification listeners. Clear the example's active instance before awaiting disposal.
- Pause also releases controller inputs. Visibility changes and long scheduling gaps invalidate the previous ride/workout context.
- Browser bindings use maintained wasm-bindgen/js-sys rather than requiring web-sys's unstable Bluetooth feature flags. Native Bluetooth remains on btleplug.


## Verification results

2026-11-29, Linux container: 49 native Rust tests, 8 browser adapter tests and 8 compiled-Wasm integration tests passed. Formatting and Clippy passed for native default/no-default features and Wasm. The shared library compiled for Wasm with its default feature flags, and the browser dependency boundary check passed. Physical Bluetooth, Windows/macOS runtime checks and visual browser layout checks were not performed.
