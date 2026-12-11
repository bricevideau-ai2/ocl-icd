# Rust ocl-icd loader

This directory contains a Rust port of the ocl-icd OpenCL ICD loader.  It is
selected at configure time and produces the same `libOpenCL.so` (including
versioned symbols) as the C implementation.

## Building

From the repository root:

```sh
./bootstrap                 # only if configure/Makefile.in are not present
mkdir build && cd build
../configure --enable-rust-loader
make
make check                  # runs the full testsuite plus Rust-only tests
```

Without `--enable-rust-loader`, the original C loader is built.

Requirements: a Rust toolchain (tested with rustc/cargo 1.75), Ruby (used by
the existing `icd_generator.rb`), and the usual C build dependencies.  The
only crate dependency is `libc`.  Cargo is invoked with `--locked`; in an
offline environment set `CARGO_NET_OFFLINE=true` (as this sandbox does) so it
uses the local registry cache.

To use the freshly built loader without installing it:

```sh
LD_LIBRARY_PATH=/path/to/build/.libs clinfo
```

The build is also covered by `make distcheck`:

```sh
make distcheck DISTCHECK_CONFIGURE_FLAGS=--enable-rust-loader
```

## How it is put together

* `rust/gen_rust.rb` loads `ocl_interface.yaml` through the existing
  `icd_generator.rb` and emits typed Rust FFI declarations, the dispatch
  table, all exported OpenCL entry points, and the version script inputs.
* `rust/src/lib.rs` contains discovery, environment handling, platform
  sorting, layer support, `cl_khr_icd2`, deinitialization and the specific
  loader entry points.
* `rust/build.rs` runs the Ruby generator into Cargo's `OUT_DIR`.
* The resulting Rust `staticlib` is linked into `libOpenCL.la`; the existing
  `ocl_icd_loader_gen.map` version script is applied by libtool, so the
  exported symbol set and symbol versions match the C loader.

## Tests

`make check` runs the upstream testsuite (34 tests) and, for the Rust loader,
`tests/rust_loader_extra.sh`, which verifies:

* the library under test contains the Rust marker (a gate that fails if the C
  loader is used instead);
* platform sorting still works;
* vendor drivers are unloaded in reverse load order, independent of platform
  sorting.

## Known limitations

See `DECISIONS.md` and `REPORT.md`.  In short: debug logging is less detailed
than the C loader, the port has only been run on Linux/aarch64 here, and the
macOS CI job is provided but was not executable in this environment.

## Implementation layout

- `rust/src/lib.rs` — OpenCL types, constants, module declarations and the
  library destructor.
- `rust/src/ffi.rs` — the FFI boundary: libc/`dlopen` calls, raw-pointer
  helpers, `DlHandle`, `PlatformPtr`, and the OpenCL-specific C ABI bodies.
- `rust/src/loader.rs` — safe discovery, sorting, layer, platform and
  teardown logic.
- `rust/src/sync.rs` — the small spin lock protecting mutable loader state.
- `rust/src/generated.rs` (generated at build time) — typed dispatch tables
  and the C ABI entry points, produced by `gen_rust.rb` from
  `ocl_interface.yaml`.  Unsafe operations are written out explicitly with
  per-site `SAFETY` comments; no macros hide them.

The dispatch hot path uses an immutable, atomically published `HotState`
snapshot, so normal OpenCL calls do not take the state lock.  See
`DECISIONS.md` for the unsafe-containment design and `REPORT.md` for the
measurements.
