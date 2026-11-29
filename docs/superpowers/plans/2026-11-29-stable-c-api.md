# Stable C API implementation plan

> Execute inline in this session, as authorized by “build it”. No additional approval gate or delegation is needed.

**Goal:** Provide a documented ABI 4 for native hosts without exposing Rust ownership or layout.

**Architecture:** Keep the existing C entry points, replace implicit failure conventions with status returns, and move wire structures to a dedicated module. Preserve the shared engine and browser API. Migrate Java at the same time.

**Tech stack:** Rust repr(C), C11/C++11, Java 25 FFM, existing Cargo CI.

**Spec:** ../specs/2026-11-29-c-api-design.md

## Constraints and review focus

No new dependencies or target directory. Preserve SIM/ERG/workout behavior. Test truncated headers before full reads, non-consuming event probes including NULL with nonzero capacity, malformed UTF-8 remember input, all reserved bytes and invalid booleans, and concurrent callers with exclusive destruction.

- [x] Add ABI types, status codes, initialization and safe boundary validation in `crates/velocore-ffi/src/types.rs` and `lib.rs`; add contract tests in `tests.rs`. Expose engine closure state for boundary errors.
- [x] Rewrite `include/velocore.h`, document ownership/version/error/JSON/threading rules in `docs/c-api.md`, and migrate `examples/c/demo.c` plus an independent C/C++ ABI test.
- [x] Update the sibling Java binding and integration checks to ABI 4 without changing its application-facing readings.
- [x] Run Rust tests and Clippy, compile/run the C/C++ consumers, run the Java/native checks, and verify the unaffected browser adapter. Update CI to compile consumers on all native platforms.

## Results

- 54 default-feature Rust tests and 51 no-default-feature tests passed, including seven FFI boundary tests.
- Native Clippy with and without default features, Rust formatting, and the core Wasm compile passed.
- C11 and C++11 ABI checks and the simulated C demo compiled with warnings as errors and ran against the shared library.
- Java 25 dependency-free FFM checks passed. The sibling VoxVelo binding, wrapper and integration checks compiled; Java/native checks passed using cached Minecraft classes and the simulated no-feature native library. The full Minecraft Gradle build was not rerun.
- Eight Web Bluetooth adapter tests and the browser dependency boundary passed. Regenerated license notices are unchanged; the only added dependency is a Tokio dev dependency already present in the workspace.
- Independent read-only review found no concrete correctness, memory-safety or ABI compatibility issues.
- Physical hardware and Windows/macOS runtime consumers were not exercised locally; native CI includes their C/C++ consumers.
