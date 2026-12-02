# Generated bindings implementation plan

**Goal:** Generate C and Java ABI declarations and detect drift.
**Architecture:** Rust extern functions and repr(C) types feed cbindgen; its header feeds jextract. Generated files are checked in, with independent ABI tests.
**Spec:** ../specs/2026-12-02-generated-bindings-design.md

## Constraints

Preserve ABI 4, C field names, shared panic boundaries, and Rust 1.89 compatibility. Do not require generators for ordinary builds. Pin cbindgen 0.29.4 and jextract 25-jextract+2-4. Keep artifacts small and use the shared Cargo cache.

## Tasks

- [x] Replace macro exports with explicit extern functions and flatten Rust version fields, preserving layouts. Move constants and docs from the manual header into Rust. Add cbindgen config and regeneration/check command.
- [x] Generate Java 25 FFM files into bindings/java, add deterministic regeneration/check command, and migrate the standalone Java consumer to generated accessors.
- [x] Add pinned generator setup and drift checks to CI, document usage, and run Rust/C/C++/Java consumers.

## Review focus

Check exported symbol completeness; retained panic boundaries; C source and binary compatibility; deterministic generated Java output without machine paths; and library loading before Java method resolution. Keep independent ABI baseline assertions in the consumer tests.

## Validation

Pinned setup and deterministic drift checks passed. Check mode rejected modified and stale files without mutating tracked outputs. All 32 C function names and 46 numeric constants match the prior header; independent review also compared complete normalized signatures. Seven FFI tests, no-default-feature Clippy, formatting, C11/C++11 runtime consumers, C simulation demo, generated Java 25 runtime consumer, and eight browser adapter tests passed. Native runtime verification used the no-default-feature library on Linux. Windows/macOS generated Java consumers are configured in CI and were not run locally.
