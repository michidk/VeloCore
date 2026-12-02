# AGENTS.md

velocore is a Rust workspace that connects smart trainers, sensors and OpenBikeControl controllers to games.
README.md describes what it does; this file is for working on the code.

## Layout

| Crate | What it is |
| --- | --- |
| `crates/openbikecontrol` | Pure OpenBikeControl codec and controller input state, independent of VeloCore and all I/O. |
| `crates/velocore` | The library. Pure protocol modules (`ftms`, `sensors`, `shifting`, `pacing`, `limits`) and the `engine` that runs them against devices. |
| `crates/velocore-ffi` | The C ABI, built as `velocore.dll` / `libvelocore.so` / `libvelocore.dylib`, generated into `include/velocore.h` with cbindgen. |
| `crates/velocore-web` | Browser Web Bluetooth adapter and Wasm/JavaScript bindings over the same engine. |
| `crates/velocore-cli` | A command line tool for trying hardware without a game. |

- The engine is one task that owns all device state; everything else talks to it through channels. Async work such as
  connecting or a control point command runs in spawned tasks that report back with a generation number, so results
  of an attempt that was torn down meanwhile are dropped.
- `engine/transport.rs` is the seam to the platform. `engine/btle.rs` implements it over btleplug, `engine/fake.rs`
  with simulated devices. Engine behaviour is tested against the fake with tokio's paused clock in `engine/tests.rs`.
- `engine/execution.rs` owns target-specific tasks and clocks. Native shared pointers and futures retain thread safety; Wasm uses local tasks and Rc. Keep all sockets, runtime construction and btleplug dependencies native-only. Browser chooser calls must happen before yielding in a user gesture.
- Features: `ble` (btleplug) and `network` (OpenBikeControl over TCP and mDNS), both on by default.
- The C header and low-level Java FFM bindings are generated. Run `bun run setup:bindings` once on Linux x86-64, then `bun run generate:bindings` after changing Rust declarations. `bun run check:bindings` rejects drift. ABI 4 uses versioned ABI-owned layouts and explicit status codes; see `docs/c-api.md`. Keep ABI structs independent of engine structs, reserved bytes initialized, and all fallible exports inside the shared panic boundary. When an ABI struct or exported function changes, regenerate the bindings and update
  the layout test in `velocore-ffi`, the C/C++ contract checks in `tests/c/abi.c`, and bump `VC_ABI_VERSION` when
  the change is incompatible.
- Player-facing text never comes from this library. Errors are stable `ErrorKind` codes that hosts translate.
- The protocol modules started as ports of VoxVelo's Java fitness library; their tests reuse its test vectors.
  Keep behaviour identical unless a change is deliberate.

## Build and check

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
VELOCORE_QUIET=1 cargo test --workspace
cargo clippy -p velocore-web --target wasm32-unknown-unknown -- -D warnings
bun run build:web
bun run test:web
bun run test:wasm
```

Linux builds of the `ble` feature need `libdbus-1-dev` and `pkg-config`. Without them, use
`--no-default-features --features network`.

## Conventions

- Hard tabs and 140 columns (`rustfmt.toml`). Doc comments are plain sentences about behaviour.
- Commit messages and PR titles follow Conventional Commits, e.g. `fix(engine): keep the link while a role remains`.
- Releases are tag-driven (`v<version>`) through `.github/workflows/release.yml`. Run `bun scripts/licenses.mjs`
  after dependency changes.
- Do not commit agent or tool state (`.claude/`, `.agents/`, `.gitnexus/`, `.codex/`, `.serena/`).
