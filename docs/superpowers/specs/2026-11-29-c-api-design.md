# Stable native C interface

The user approved implementation of the native FFI contract after the interface discussion. VeloCore is a reusable engine for C/C++, managed languages and game engines. The Rust API and browser API remain native to their environments.

## Approach

Evolve the existing C entry points into ABI 4 rather than introduce a second overlapping API. All fallible calls return fixed int32 status codes. Keep opaque engine pointers, synchronous input copying, typed snapshots and JSON for variable-sized discovery/events/diagnostics. Add typed gear configuration and direct Bluetooth/TCP connection helpers so a C host need not construct JSON. Migrate the existing Java consumer alongside the header. Generating bindings for every language and changing Bluetooth protocols are outside this change.

## Contract

- Versioned options, settings, ride, gears and snapshots start with uint32 struct_size and abi_version. Initializer functions fill defaults. Reject smaller baseline structures and incompatible ABI versions before reading their bodies; accept larger structures and leave unknown output tails untouched. Freeze ABI 4 baseline sizes. Future compatible fields are appended and omitted fields retain defaults.
- C-visible layouts are independent of Rust engine types, with explicit reserved bytes. Use C calling conventions, fixed-width scalar fields, standard pointer/size_t buffers, native alignment and UTF-8 strings. Supported native targets are 64-bit Windows, macOS and Linux.
- Statuses distinguish success, no event, insufficient buffer, invalid arguments, incompatible ABI, closed engine, unsupported build feature and internal failure. Status text is immutable library-owned static storage.
- No borrowed output allocations cross the boundary. JSON calls take capacity and a required-size output, including the terminal NUL. Queries and short buffers never consume events or partially write. Invalid UTF-8 is an error, including remember-device operations.
- Commands validate before enqueueing. Success means submission, never hardware acknowledgement. Role events, snapshots and diagnostics carry asynchronous results and actual trainer capability/acknowledgement state.
- Ordinary calls are thread-safe, event polling is serialized and destructive, and hosts should designate one event consumer. Destroy requires exclusive access, takes a pointer to the owned handle, clears it, is repeatable on NULL, and may block for the engine shutdown timeout. Stale/non-library pointers and racing destruction remain caller errors.
- Catch unwinding panics at every fallible entry point. Invalid pointers, process abort and allocation failure are outside recoverable errors. No callbacks into foreign runtimes.
- Validate booleans, modes, finite physical values, gear lists, flags and device identity at the boundary. Rust remains responsible for FTMS limits and capability checks. Workout ownership retains its existing rules.

## Verification

Rust boundary tests cover invalid inputs, version negotiation, larger buffers, event probes/retries, typed configuration, lifetime, concurrency and simulated telemetry. C and C++ compile and run against the actual shared library in CI. The Java FFM integration exercises the same ABI. No physical-device compatibility claims follow from simulation tests.
