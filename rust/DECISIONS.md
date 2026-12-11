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
