# Native C API

VeloCore's native interface is declared in [velocore.h](../crates/velocore-ffi/include/velocore.h). Link `velocore.dll` on Windows, `libvelocore.dylib` on macOS or `libvelocore.so` on Linux. Static libraries expose the same functions. Supported native targets are x86-64 and ARM64. The C calling convention and natural platform alignment apply. Do not pack structures or transfer raw structs over a network.

The Rust and browser bindings use the shared engine directly. The C interface contains no Rust enums, strings, containers, runtime handles or callbacks. `VcRoleStatus.error` uses positive device error categories from the header; synchronous `VcStatus` codes are a separate namespace.

## Start and stop

Check `vc_abi_version() == VC_ABI_VERSION` before calling functions whose signatures depend on the ABI. Initialize options, settings, ride and snapshot structures with their initializer and `sizeof` the allocation. Initializers set the version header, defaults and reserved fields. Their outputs need not be initialized first.

```c
VcEngineOptions options;
VcEngine *engine = NULL;
VcStatus status = vc_options_init(&options, sizeof options);
if (status == VC_OK) {
    options.flags = VC_SIMULATED;
    status = vc_create(&options, &engine);
}
/* Handle status before using engine. */
/* After joining all other callers: */
if (engine != NULL) status = vc_destroy(&engine);
```

Creation copies its options. A successful handle has one owner and any number of temporary aliases; it has no implicit reference count. Creation requires `*out == NULL` and leaves that pointer unchanged on failure. Keep the shared library loaded for every handle and call that uses it.

All ordinary calls can run concurrently and briefly lock shared state; they are not hard real-time operations. Commands return promptly and queue work on the engine. They do not wait for Bluetooth or trainer acknowledgement. Creation starts runtime threads. Destruction is blocking, neutralizes trainer control, closes links and waits up to approximately six seconds for cleanup. Stop and join every caller before destroying. `vc_destroy(&engine)` clears the owner's pointer and repeated destruction of that NULL pointer succeeds. Destruction must not race another call, and no alias is valid afterwards. Unloading a library with live handles is invalid.

VeloCore never calls into the host. Hosts control event polling. Each event is consumed once across all pollers; use one polling thread if delivery to a particular caller matters. Mutex scheduling between callers is not an application-level ordering guarantee. Poll regularly: the current engine event queue is unbounded.

## Status and asynchronous results

| Status | Meaning |
| --- | --- |
| `VC_OK` | Output copied or command submitted. |
| `VC_NO_EVENT` | The event queue is empty; required size is zero. |
| `VC_BUFFER_TOO_SMALL` | Retry with the reported capacity; no partial output or consumed event. |
| `VC_INVALID_ARGUMENT` | Null required pointer, invalid UTF-8/JSON, unsupported flag, invalid boolean/enum or invalid physical/configuration value. |
| `VC_INCOMPATIBLE_ABI` | Structure has an incompatible ABI version or is smaller than the baseline. |
| `VC_CLOSED` | The engine actor has stopped accepting commands. |
| `VC_INTERNAL_ERROR` | Runtime startup, serialization or an unwinding Rust panic failed. |
| `VC_UNSUPPORTED` | This build has no requested network feature. |

Use `vc_status_message` for developer-facing text. It returns immutable static UTF-8 owned by the library, valid until library unload. Never free or modify it. Unknown codes have a fallback message. There is no mutable global last-error state.

A successful connection request does not mean a device connected. Read role state and error categories from snapshots or role events. A successful settings request does not prove the selected control mode is supported. Inspect diagnostics: `selected_mode` is the host choice, `active_mode` is set only after acknowledgement, and `capabilities` and `support` explain rejection. Workouts exclusively own ERG control until `vc_set_workout_power(engine, NAN)` clears them. Dynamic road ERG remains a separate setting.

`vc_features` describes what was compiled into the library. It does not describe connected device capabilities or guarantee OS permissions. A native build without Bluetooth can still create an engine for network controllers; its snapshot reports Bluetooth unavailable. Simulated engines work without hardware.

## Ownership and buffers

Input structures, strings and gear arrays are borrowed only for the duration of the call. Inputs are copied before return, including array data and device identities. Strings must be NUL-terminated UTF-8; invalid encoding is rejected. NULL is special only where documented: a NULL ride ends the ride, and a NULL remembered device explicitly forgets it. An invalid remembered-device string never clears the previous choice.

JSON outputs use caller-owned buffers and a non-NULL `size_t *required`. Capacity and required size count bytes, including the terminal NUL. NULL buffer with zero capacity is a size query. NULL buffer with nonzero capacity is an error. A size query returns `VC_BUFFER_TOO_SMALL` if output exists, or `VC_NO_EVENT` for an empty event queue. Short buffers are untouched. The pending event stays available across queries and short-buffer retries. A successful copy is the only operation that consumes it.

Device lists and diagnostics can change between sizing and copying. Retry if they grow; set a reasonable allocation ceiling in your binding. Never print or parse a buffer unless status is `VC_OK`. The C demo demonstrates resizing and error handling without assuming a maximum event size.

Pointers must be aligned and valid for their documented extent. Input and output arguments must not overlap. NULL checks and structure headers do not validate arbitrary pointers. Invalid addresses, stale handles, incorrect allocation extents, concurrent destruction, process abort and allocation failure cannot be converted into recoverable statuses. Unwinding panics are caught at every fallible C export; `VC_INTERNAL_ERROR` does not guarantee the engine can continue, so stop using it and destroy it exclusively.

## Version and layout policy

ABI 4 intentionally replaces the early ABI 3 signatures. A library upgrade requires migrating those hosts once. All ABI 4 baseline structures start with `uint32_t struct_size` and `uint32_t abi_version`. Non-NULL versioned pointers must expose the complete 8-byte header even when testing incompatible sizes. VeloCore checks it before reading the rest of an input or writing a snapshot.

| Structure | ABI 4 baseline bytes on supported targets |
| --- | --- |
| `VcEngineOptions` | 16 |
| `VcSettings` | 40 |
| `VcRide` | 48 |
| `VcGearConfig` | 24 |
| `VcRoleStatus` | 8 |
| `VcSnapshot` | 136 |

Reserved fields must remain zero. Every C-visible padding slot is an explicit reserved field and is initialized. Baseline field offsets, numeric codes, signatures and semantics are frozen. Compatible releases may append fields or functions, never move or reinterpret fields. New libraries must continue accepting the baseline prefix and default omitted new input fields. Old libraries accept larger structures and ignore unknown input tails; they leave unknown output tails unchanged and retain the caller's `struct_size`. Do not depend on unknown output fields unless the library explicitly advertises them. A breaking change increments the ABI version. Recheck source compatibility and language bindings before doing that.

Settings and ride values are validated synchronously, using the bounds listed in the header. Invalid inputs leave the current configuration unchanged. Trainer protocol values are additionally clamped by the shared engine. `vc_shift` clamps to drivetrain ends, while `vc_set_gear` accepts 1..64 and clamps to the current configured count.

Typed gears do not allocate foreign memory:

```c
double ratios[] = {0.8, 1.3, 2.0};
VcGearConfig gears = {sizeof(VcGearConfig), VC_ABI_VERSION, ratios, 3, 2};
VcStatus status = vc_set_gears(engine, &gears);
```

`vc_set_gears_json` is a convenience for hosts that already store the configuration as JSON. Both paths use the same validation and copied engine configuration.

## JSON schema 1

`vc_json_version()` identifies the compatibility contract for JSON returned through this C API. Consumers must tolerate unknown object fields and future event types. Incompatible required-field/type/meaning changes increment the schema version. Names below are stable. Diagnostic prose, packet text and counters are developer information, not machine-readable error identifiers. Missing optional measurements are JSON null.

`vc_devices` returns an array. A Bluetooth device has `transport: "bluetooth"`, `id`, `name`, nullable `rssi`, and `roles`, an array of role strings: `trainer`, `power_meter`, `heart_rate`, `controller`. A network controller has `transport: "network"`, `key`, `name`, `host`, `port`, nullable `rssi` and `roles`. A device object can be passed back to `vc_connect` or saved for `vc_remember`; extra discovery fields are ignored. A key beginning `net:` is resolved by discovery. Other network keys require a host and nonzero port. Platform Bluetooth identifiers are opaque; do not assume they are MAC addresses.

For hosts that do not construct JSON, `vc_connect_bluetooth(engine, role, id)` selects a platform Bluetooth identifier. `vc_connect_tcp(engine, host, port)` selects an OpenBikeControl controller directly. Both remember their selected device for reconnecting.

Events use a `type` discriminator:

| Type | Fields |
| --- | --- |
| `bluetooth` | `available` boolean and `reason` string |
| `role` | `role` string, `state` string (`disconnected`, `connecting`, `connected`), nullable `device`, nullable `error` snake-case category and nullable `detail` |
| `pairing` | `device` identifier and `active` boolean |
| `gear` | one-based `gear`, `ratio` and signed `delta` |
| `press` | integer `button` identifier |

Role event errors are the snake-case names corresponding to the header's `VC_ERROR_*` values, such as `not_found`, `pairing_stale` or `permission_denied`. They are distinct from synchronous status codes.

`vc_diagnostics` returns null without a trainer. Otherwise it returns an object with `selected_mode`, `effective_mode`, nullable `active_mode` (`sim` or `erg`), `owner` (`road` or `workout`), `capabilities`, nullable `power_range`, nullable `requested_power`, nullable `acknowledged_power`, `support` (`initialising`, `unsupported`, `supported`), `controlling`, `indications_ready`, requested/written/acknowledged grade values, counters and diagnostic strings. Use snapshot fields and stable categories for application logic; display/record other diagnostics as appropriate.

## Verification and examples

`examples/c/demo.c` connects simulated trainer and heart-rate devices, configures typed gears, updates the road, reads telemetry and drains events with resizing. `tests/c/abi.c` compiles as both C11 and C++11 and checks the actual library's layouts, version negotiation, ownership and status behavior. Native CI runs the C/C++ consumers on Linux, macOS and Windows. The dependency-free `tests/java/AbiChecks.java` exercises the actual C library through generated Java FFM bindings on Linux, macOS and Windows. Rust tests exercise truncated headers, larger structures, invalid configuration and UTF-8, event retries, closed actors, concurrency and repeated exclusive destruction.

These are simulated and software-boundary checks. Physical trainers, Bluetooth permissions and OS-specific runtime behavior still need hardware testing.


## Generated declarations

Rust in `crates/velocore-ffi/src` defines the ABI layouts, constants and exports. cbindgen 0.29.4 generates the C header. OpenJDK jextract 25-jextract+2-4 generates the Java 25 FFM sources in [bindings/java](../bindings/java). Both outputs are checked in, so ordinary Rust and consumer builds need neither generator. The browser package continues using wasm-bindgen.

Use Linux x86-64 as the canonical generation host, matching CI:

```sh
bun run setup:bindings
bun run generate:bindings
bun run check:bindings
```

Setup downloads checksum-pinned generator binaries into local `.codex/bindgen` tool state. jextract includes its own runtime. Check mode generates into a temporary directory, compares all output including stale Java files, and leaves tracked files untouched. Do not edit generated declarations. Move declaration comments into Rust, and keep the independent ABI size and offset assertions in the consumer tests.

jextract resolves Linux `size_t` through C `unsigned long`. The generation script maps that layout to FFM's canonical `size_t` so the same Java sources work with Windows' 32-bit C `long` on supported 64-bit targets. The script rejects C long declarations that would make this mapping ambiguous. Explicit Rust exports retain the same shared panic boundary and ABI 4 layouts; flattening Rust's version fields preserves existing C field access.

The native archives contain the C header. Java applications can compile the checked-in generated sources and use their own ownership wrapper. Load the absolute native library path with `System.load` before using `VeloCoreNative`, and run with `--enable-native-access=ALL-UNNAMED` for a classpath application. Named modules should enable access for their module instead. Keep the library loaded while calls or handles remain live.

```java
import dev.velocore.ffi.*;
import java.lang.foreign.*;

System.load(absoluteLibraryPath);
try (Arena arena = Arena.ofConfined()) {
    MemorySegment options = VcEngineOptions.allocate(arena);
    int status = VeloCoreNative.vc_options_init(options, (int) VcEngineOptions.sizeof());
    // Check status before using the initialized structure.
}
```

`tests/java/AbiChecks.java` demonstrates complete create, configure, telemetry, event and destroy calls with generated accessors. Higher-level wrappers still own synchronization, lifecycle and status handling. Regeneration cannot establish that an ABI change is compatible; the independent C/C++ and Java checks retain fixed ABI 4 baselines.


## Native build ownership

VeloCore owns the native build matrix in `.github/workflows/natives.yml`. Its reusable workflow accepts an immutable VeloCore `revision`. Consumers can call a pinned revision of that workflow and download its `velocore-natives-*` artifacts, which contain `<os>-<arch>/<library>` directories. VeloCore releases reuse the same workflow and publish platform archives containing the library, C header, Java sources and licenses.

Generated Java declarations remain under `bindings/java` in this repository. Consumers should resolve them from a pinned VeloCore distribution or source archive instead of checking copies into their own repositories. They still own their host-specific lifecycle wrapper and bundle the appropriate library and license notices with their application.
