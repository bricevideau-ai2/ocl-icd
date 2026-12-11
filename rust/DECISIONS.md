# Design decisions and notes

This file records choices made while porting the loader to Rust.  It is
written for reviewers; `REPORT.md` contains the verification results.

## Build integration

* The Rust loader is built as a `staticlib` and linked into the libtool
  `libOpenCL.la` with `--whole-archive` (or `-force_load` on macOS).  This
  keeps the existing libtool versioning, soname, install rules and test
  programs unchanged.  A `--enable-rust-loader` configure option selects it;
  without the option the original C sources are built exactly as before.
* The Rust source is generated at build time by `rust/gen_rust.rb`, which
  reuses `IcdGenerator.load_database` from the existing `icd_generator.rb`.
  This guarantees that dispatch-table indices and exported entry points stay
  in sync with the C loader.  `rust/build.rs` invokes Ruby and writes into
  Cargo's `OUT_DIR`, so out-of-tree builds and `make distcheck` work.
* Only the `libc` crate is used.  `dlopen`/`dlsym` are called directly so the
  loader does not depend on a second abstraction layer.

## ABI and dispatch

* The Rust `_cl_icd_dispatch` is a `#[repr(C)]` structure with one typed
  `Option<unsafe extern "system" fn(...)>` per entry, in the same order as
  `ocl_icd.h`, including the `clUnknownN` padding entries.  `Option<fn>` has
  the same layout as a nullable C function pointer.
* All OpenCL entry points are generated with their real signatures.  The
  dispatch call sites use those typed function pointers; there is no generic
  untyped call mechanism.
* `cl_khr_icd2` loader-managed dispatch is supported: the tag is checked in
  the platform's first dispatch entries, a `_cl_disp_data` is allocated, the
  dispatch table is populated through `clIcdGetFunctionAddressForPlatformKHR`
  and the vendor is given the pointer with `clIcdSetPlatformDispatchDataKHR`.
* `CL_API_CALL` is mapped to `extern "system"`, which is the platform C
  calling convention on all targets supported by the C loader.
* Native libc types are used for platform calls rather than fixed-width
  integers (for example `libc::mode_t` for `st_mode`, which is `u16` on
  macOS and `u32` on Linux).

## Behaviour

* Platform sorting is stable and only permutes the `_picds` array; the
  `_icds` array keeps load order.  Deinitialization unloads vendor libraries
  in reverse load order.  (The C loader happens to iterate forward; the task
  explicitly requires symmetric unloading, so the Rust port does reverse
  order.  This is observable only through library destructors.)
* Vendor libraries are only `dlclose`d when all their platforms reported
  `cl_khr_icd_unloadable` and `CL_PLATFORM_UNLOADABLE_KHR` true, matching the
  C loader's `num_platforms` accounting.
* `OCL_ICD_FORCE_LEGACY_TERMINATION` and
  `OCL_ICD_DISABLE_DYNAMIC_LIBRARY_UNLOADING` are honoured.
* Environment variable values are read as bytes through `getenv`, matching C
  behaviour for non-UTF-8 paths.
* `clGetICDLoaderInfoOCLICD` reports the same strings as the C loader
  (`OpenCL 3.1`, package version/name, `OCL Icd free software`).
* The loader has a `.fini_array` (Linux) / `__mod_term_func` (macOS)
  destructor that calls the deinitialization routine, mirroring the C
  destructor.  A guard makes deinitialization idempotent.
* `cllayerinfo` is also built from the Rust implementation; a tiny C launcher
  calls `ocl_icd_rust_cllayerinfo`, which uses the same layer discovery and
  silences output around init/deinit just like the C tool.

## Known limitations / differences

* Debug messages are intentionally less detailed than the C loader's: the
  `OCL_ICD_DEBUG` bitmask is honoured, but file/line/function prefixes and
  the `clErrorStr` table are not reproduced.  No test depends on them.
* `OCL_ICD_PLATFORM_SORT` uses a stable sort.  The C loader uses `qsort`,
  whose order for platforms comparing equal is unspecified; both are valid
  for the testsuite.
* The C loader leaks a few allocations on some error paths (for example an
  ICD that is opened but rejected before platform discovery, or a layer that
  fails its version query).  The Rust port closes/frees some of these, so its
  leak profile is not byte-for-byte identical; see `REPORT.md`.
* `clCreateContextFromType` with a non-NULL default platform that is invalid
  returns `CL_INVALID_PLATFORM` instead of dereferencing a null pointer.
  This only differs in a case where the C loader would crash.
* On macOS the Rust static library is linked with `-force_load`; symbol
  version scripts are not used on macOS, matching the existing C build.
* The port targets the same platforms as the C loader; it has only been
  exercised on Linux/aarch64 here.  macOS CI is provided but could not be run
  in this environment.

## Unsafe-code containment (rust-port-unsafe branch)

The original port mirrored the C file's global `static mut` variables and
raw-pointer operations.  This revision separates the loader into three
layers:

* `ffi` contains the raw-pointer/libc/`dlopen`/`dlsym` helpers and the
  OpenCL-specific C ABI bodies.
* `loader` contains discovery, sorting, layer, platform bookkeeping and
  unload-ordering logic.
* `generated.rs` contains the C ABI entry points and typed dispatch tables.

### No macros hiding unsafe

The first version of this refactor used helper macros (`ffi_call!`,
`ffi_read!`, `ffi_write!`, `ffi_ref!`, `cstr_bytes!`, and friends) that
expanded to `unsafe { ... }`.  Review correctly pointed out that this made
`grep -n unsafe` lie by omission.  All such macros have been removed.
Every raw pointer dereference, raw function-pointer call, libc call and
`dlopen`/`dlsym` call is now an explicit `unsafe { ... }` block at its call
site, with a `// SAFETY:` comment stating the invariant that holds there.
`loader.rs` contains 34 such blocks and `ffi.rs` 68; the generated source
contains 1015.  There are no `macro_rules!` definitions for these
operations.

The generated entry points are also explicit `pub unsafe extern "system"`
functions rather than output of an `ffi_fn!` macro.  The generator emits a
`// SAFETY:` comment for every entry point, every dispatch call, every
`fn_from_addr` conversion, and every raw out-pointer write, naming the
function and argument involved.

### Safe-wrapper audit

Review found that `set_err` was a safe function writing through a raw
caller pointer.  It is now `pub(crate) unsafe fn set_err` with a `# Safety`
contract, and every call site has an explicit unsafe block.

The same audit was applied to the rest of `ffi` and the generated code:

* `platforms_from_raw`, `get_function_addr`, `free_hot_state`, and
  `query_platform_string` are now `unsafe fn` with `# Safety` contracts.
* `getenv_bytes` validates that its input contains a NUL before calling
  `getenv`; `get_function_addr` validates the symbol name.  These are
  genuinely safe wrappers rather than unsafe contracts hidden behind a
  safe signature.
* `lookup_extension_function` remains safe: it returns a raw address value
  but never dereferences or calls it.
* `DlHandle` and `PlatformPtr` keep their private raw fields and `unsafe`
  constructors, so safe code cannot fabricate invalid handles.
* `hot_state`, `publish_hot_state`, and `activate_deinit_hot_state` are
  safe because they only read or publish immutable snapshots; freeing the
  snapshot (`free_hot_state`) is unsafe and is called only from the
  destructor.

### Global state

There is no `static mut`.  Mutable state is owned by
`SpinLock<LoaderState>`.  `SpinLock` is a small `UnsafeCell`-based lock in
`sync.rs`; its only unsafe code is the `Sync` impl and the two accessor
methods.  A spin lock was chosen over `std::sync::RwLock`/`Mutex` because
the loader never calls vendor or layer code while holding the lock, and an
early `RwLock` prototype was slower on the dispatch hot path.  A
standalone microbenchmark on this ARM host measured about 13.6 ns per
lock/unlock pair for the spin lock and about 15.3 ns for
`std::sync::Mutex`; the final design avoids taking either lock on the
dispatch hot path.

The dispatch hot path is lock-free.  `ffi::HotState` is an immutable
snapshot containing the first layer's dispatch table (or the deinit table)
and the platform handle list.  It is published through an `AtomicPtr`:

* initialization builds the snapshot and stores it in `OWNED_HOT_STATE`
  before publishing it in `HOT_STATE`;
* deinitialization swaps `HOT_STATE` to a static deinit snapshot, so
  readers that already loaded the old snapshot remain valid;
* the owned snapshot is freed only by the library destructor, after the
  active pointer is cleared.

This avoids a lock on every OpenCL call while keeping the snapshot alive
for any reader that raced with deinitialization.  `DEFAULT_PLATFORM` is a
`OnceLock<Option<PlatformPtr>>`, and the debug/assume-extension flags are
atomics or `OnceLock`s.

### What remains unsafe and why

* C ABI entry points must be `unsafe extern`: their arguments are raw
  pointers whose validity is guaranteed by the OpenCL caller.
* `ffi` contains 15 unsafe helper functions and 68 explicit unsafe blocks.
* `loader` contains 34 explicit unsafe blocks for vendor/layer calls.
* `sync.rs` contains the `SpinLock` `Sync` impl and two accessor blocks.
* `generated.rs` contains 402 `unsafe extern` entry points, 134
  `unsafe extern` function-pointer type aliases, the unsafe
  `_populate_dispatch_table`, and 1015 explicit unsafe blocks.
* The extension lookup table stores function addresses as `usize` (a
  runtime cast).  `fn_from_addr` converts a raw address back to a typed
  function pointer with the only `transmute_copy` in the crate.
* `DlHandle` and `PlatformPtr` have `Send`/`Sync` impls because they are
  process-wide handles protected by the loader state lock.

Every one of these sites carries a `// SAFETY:` comment.  The counts are
reported in `REPORT.md`, including the generated code that the old macros
used to hide.

`#![deny(unsafe_op_in_unsafe_fn)]` is enabled.  The crate builds with
rustc 1.75 and no new dependencies.
