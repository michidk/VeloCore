# Generated native bindings

The approved approach makes Rust the source of truth for ABI 4. Generate the C header with cbindgen 0.29.4 and Java 25 FFM bindings with OpenJDK jextract 25-jextract+2-4. Keep wasm-bindgen for browser bindings and handwritten ownership wrappers and independent consumer checks.

Expose ordinary Rust extern functions so cbindgen works on stable Rust without macro expansion. Preserve the shared panic boundary. Flatten version header fields in Rust to preserve existing C field names and binary layouts. Move C-only constants and declaration documentation into Rust. Check in generated files and reject regeneration differences in CI. Ordinary library builds must not require either generator.

Alternatives were UniFFI, which would add a second interface and migration, and manual declarations, which retain duplication. Neither fits the immediate stable C ABI requirement. Redguard Preservation provides a C API precedent but currently maintains its header manually.

No new language facades, hardware behavior changes, or ABI version bump. Keep independent size/offset assertions and verify generated Java calls against a simulated engine. Pin generators and document regeneration and Java library loading.
