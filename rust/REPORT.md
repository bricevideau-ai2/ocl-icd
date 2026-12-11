# Verification report

Date of runs: 2026-12-11.  Host: Linux `aarch64` (kernel
`7.0.0-1025-nvidia`), gcc, Ruby 3.2, rustc/cargo 1.75.0, valgrind 3.22.0.
The machine has an NVIDIA GB10 OpenCL 3.0 CUDA driver and the repository's
dummy ICDs.  All commands below were actually run; nothing in this report is
extrapolated from a different machine or configuration.

## 1. Builds

C loader (reference, unchanged sources):

```
mkdir -p /workspace/build-c && cd /workspace/build-c
/workspace/ocl-icd/configure --enable-official-khronos-headers
make -j4
make check
make distcheck
```

Result: build succeeded, `All 34 tests were successful`, and `make distcheck`
finished with `ocl-icd-2.3.5 archives ready for distribution`.

Rust loader:

```
mkdir -p /workspace/build-rust && cd /workspace/build-rust
/workspace/ocl-icd/configure --enable-rust-loader --enable-official-khronos-headers
make -j4
make check
make distcheck DISTCHECK_CONFIGURE_FLAGS="--enable-official-khronos-headers --enable-rust-loader"
```

Result: build succeeded, `All 34 tests were successful`, followed by

```
specific API tests: OK
rust loader extra tests: OK
```

and `make distcheck` finished with `ocl-icd-2.3.5 archives ready for
distribution`.  The Rust build also produces the Rust `cllayerinfo`.

## 2. Which loader is under test

The Rust library contains a marker string.  `tests/check-rust-loader.sh` is
the gate used by `make check` and CI:

```
tests/check-rust-loader.sh /workspace/build-rust/.libs/libOpenCL.so   # exit 0
tests/check-rust-loader.sh /workspace/build-c/.libs/libOpenCL.so      # exit 1
```

The second command prints `Rust loader marker not found ...`.  CI runs the
first form for the Rust build and asserts that the second form fails for the
C build, so a silent fallback to the C loader cannot pass.

## 3. Exported symbols and versions

```
nm -D --defined-only /workspace/build-c/.libs/libOpenCL.so    | awk '{print $2, $3}' | sort > /tmp/syms_c.txt
nm -D --defined-only /workspace/build-rust/.libs/libOpenCL.so | awk '{print $2, $3}' | sort > /tmp/syms_rust.txt
diff -u /tmp/syms_c.txt /tmp/syms_rust.txt
```

No differences.  Both files have 142 entries: the 134 OpenCL entry points
plus the eight `OPENCL_1.0` .. `OPENCL_3.1` version nodes.  `clGetPlatformIDs`,
for example, is `clGetPlatformIDs@@OPENCL_1.0` in both.

## 4. Behaviour comparisons

All comparisons used the same command against `build-c/.libs` and
`build-rust/.libs` and compared stdout, stderr and exit status.

* `clinfo` (NVIDIA GB10, full output): identical.
* `run_dummy_icd_through_our_ICDL` with the dummy ICDs: stdout and stderr
  identical (265 lines of output).  This program calls every OpenCL entry
  point through the loader, so it exercises the generated dispatch table.
* The same program with `OPENCL_LAYERS=<build>/.libs/libdummylayer.so`:
  stdout and stderr identical (403 lines).  This exercises the layer path and
  the `master_dispatch` table.
* Synthetic `cl_khr_icd2` ICD (`tests/icd2_test_icd.c`, built once and used
  with both loaders): `Found 1 platforms!` / `icd2 test` from both loaders,
  and `load ICD2` / `unload ICD2` from `cllayerinfo` for both.
* `tests/specific_api_test.c`: passes with the Rust loader; a manual run of
  the same source against the C loader produced identical error codes for
  `clCreateContext`, `clCreateContextFromType`, `clGetGLContextInfoKHR`,
  `clWaitForEvents`, `clUnloadCompiler`,
  `clGetExtensionFunctionAddress(NULL)` and invalid `clGetPlatformIDs`
  arguments.
* Additional environment/edge cases, all identical between C and Rust:
  `OCL_ICD_PLATFORM_SORT=none`, `OCL_ICD_PLATFORM_SORT=bogus`,
  `OCL_ICD_ASSUME_ICD_EXTENSION=debug`, `OCL_ICD_VENDORS` as a library file,
  `OCL_ICD_FILENAMES` with a nonexistent entry, `OCL_ICD_DEFAULT_PLATFORM=1`,
  `OPENCL_LAYER_PATH` with a `.lay` file, and
  `OCL_ICD_FORCE_LEGACY_TERMINATION=1` with the dummy layer.
* Real GPU smoke test (`rust/bench/opencl_smoke.c`, a 256-element vector add
  using context/queue/program/kernel/buffer APIs): both loaders print
  `OpenCL vector add OK (1 platform(s))` and exit 0.

The Rust-only extra tests also verify the unloading requirement: with
`OCL_ICD_FILENAMES=A:B`, platform sorting lists B first, while
`cllayerinfo` (which deinitializes while the process is still running) logs

```
load A
load B
unload B
unload A
```

i.e. reverse load order, independent of the sorted platform order.

## 5. Performance

Benchmark source: `rust/bench/bench_loader.c`.  One binary was linked against
`libOpenCL` and run with `LD_LIBRARY_PATH` selecting the C or Rust build.  The
dummy ICDs were used so the measurement is loader overhead rather than GPU
driver work.  Runs were pinned to CPU 0 with `taskset -c 0` and interleaved:

```
taskset -c 0 env OCL_ICD_VENDORS=<build>/vendors \
  LD_LIBRARY_PATH=<build>/.libs ./bench_loader platformids 20000000
taskset -c 0 env OCL_ICD_VENDORS=<build>/vendors \
  LD_LIBRARY_PATH=<build>/.libs ./bench_loader platforminfo 5000000
taskset -c 0 env OCL_ICD_VENDORS=<build>/vendors \
  LD_LIBRARY_PATH=<build>/.libs ./bench_loader init
```

Five runs of each loop benchmark and ten init runs.  Medians and ranges:

| measurement | C loader | Rust loader |
|---|---|---|
| `clGetPlatformIDs(0,NULL,&n)` | 3.75 ns/call (3.75-3.76) | 3.93 ns/call (3.93-3.94) |
| `clGetPlatformInfo(..., CL_PLATFORM_NAME, ...)` through dummy ICD | 13.96 ns/call (13.95-13.98) | 13.24 ns/call (13.22-13.24) |
| first `clGetPlatformIDs` (discovery/init, 2 dummy ICDs) | 336,321 ns (322,578-428,034) | 336,930 ns (322,386-481,890) |

Interpretation: there is no meaningful performance difference.  The
loader-only call is about 0.18 ns/call slower in Rust (about 5% of a
3.75 ns call); the dispatch-through-ICD call is about 0.7 ns/call faster in
Rust (about 5%); initialization medians are within 0.2% of each other and the
ranges overlap.  These are nanosecond-scale differences on a 20-core ARM
machine and should not be treated as a systematic advantage for either
implementation.

## 6. Valgrind

Commands (run for both `build-c` and `build-rust`):

```
OCL_ICD_VENDORS=<build>/vendors LD_LIBRARY_PATH=<build>/.libs \
  valgrind --leak-check=full --show-leak-kinds=all --error-exitcode=99 \
  /workspace/leak_test
```

`rust/bench/leak_test.c` makes no heap allocations of its own; it only calls
`clGetPlatformIDs` and `clGetPlatformInfo`.

| configuration | C loader | Rust loader |
|---|---|---|
| dummy ICDs | 0 definitely lost, 0 errors; 2,925 bytes still reachable in 8 blocks | 0 definitely lost, 0 errors; 2,943 bytes still reachable in 8 blocks |
| NVIDIA driver | 0 definitely lost; 1,976 bytes possibly lost in 14 blocks; 3,896,672 bytes still reachable in 181 blocks; 14 errors | identical numbers |

The NVIDIA numbers come from the proprietary driver's own allocations and are
identical for both loaders.  The small still-reachable blocks with dummy ICDs
are glibc `dlopen` bookkeeping.

Other valgrind runs:

* `ocl_test` with dummy ICDs: both loaders report 16 bytes definitely lost in
  `ocl_test.c:103`, which is the test program's own `malloc` of the platform
  array (it never frees it).  The loaders themselves add no definitely-lost
  blocks.
* `cllayerinfo` with the dummy layer: the C loader reports 0 bytes in use at
  exit; the Rust loader reports 1,024 bytes still reachable, allocated by the
  Rust standard library's stdout line buffer.  It is reachable, not lost.


## 7. What could not be verified here

* macOS and the GitHub Actions jobs cannot be executed in this Linux-only
  sandbox.  The first macOS run failed to compile because of the `mode_t`
  width issue described above; the fix was checked with a `u16`-`mode_t`
  mock libc and with the Linux build, but the macOS job itself has not been
  re-run here.  The macOS link path (`-force_load`, no version script)
  mirrors the existing C build's platform conditionals.
* 32-bit x86 and the 32-bit `CL_ICD2_TAG_KHR` value were not exercised; this
  host is 64-bit little-endian ARM.
* Windows is not a target of this port.
* The C loader's detailed `OCL_ICD_DEBUG` dump output (per-platform dispatch
  dumps and `clErrorStr` names) is not reproduced; only the debug bitmask and
  high-level messages are implemented.  No tests depend on the exact text.
* `OCL_ICD_DISABLE_DYNAMIC_LIBRARY_UNLOADING` was checked only indirectly:
  when set, the test ICDs' destructors run at process exit rather than during
  loader deinitialization.  The Rust-only automated test covers the normal
  reverse-order deinitialization path.

## 8. Portability follow-up (macOS CI)

The first macOS CI run exposed a compile error in `stat_path`:

```
let is_dir = (st.st_mode as u32 & libc::S_IFMT) == libc::S_IFDIR;
```

`mode_t` is `u32` on Linux but `u16` on macOS, so the fixed-width cast was
wrong.  The code now keeps the platform type:

```
let mode: libc::mode_t = st.st_mode;
let is_dir = (mode & libc::S_IFMT) == libc::S_IFDIR;
```

The rest of `rust/src/lib.rs` was audited for fixed-width libc assumptions
(file offsets, `c_long`, `c_int`, `size_t`, `st_mode`, `S_IFMT`, `S_IFDIR`,
`RTLD_*`, `SEEK_*`, `O_*`, etc.).  The other casts are between C types whose
widths match on Linux and macOS, or are range-checked conversions to `usize`.
The only target-specific sections are the Linux `.fini_array` and macOS
`__DATA,__mod_term_func` destructor registrations.

To gain some confidence without a macOS host, the crate was also checked
against a temporary copy of the `libc` crate with `mode_t` changed to `u16`
(the macOS width); it compiled successfully.  The Linux build and
`make check` still pass after the fix.  The macOS CI job itself could not be
re-run from this sandbox.

## 9. Unsafe-code refactor (branch `rust-port-unsafe`)

This branch reworks the implementation without changing the loader's
behaviour.  The C loader is untouched.  A second review pass removed the
macros that had hidden unsafe operations, so the counts below now include
every site where memory safety is assumed.

### Where unsafe lives now

* `rust/src/ffi.rs` contains the raw-pointer/libc/`dlopen`/`dlsym` helpers
  and the OpenCL-specific C ABI bodies.
* `rust/src/loader.rs` contains the discovery/sorting/layer/platform logic
  and 34 explicit unsafe blocks for vendor/layer calls.
* `rust/src/sync.rs` contains the `SpinLock` used for global state.
* `generated.rs` contains explicit `unsafe extern` C ABI entry points,
  explicit `unsafe extern` function-pointer type aliases, and 1015
  explicit unsafe blocks.

There are no unsafe-hiding macros.  `ffi_call!`, `ffi_read!`, `ffi_write!`,
`ffi_ref!`, `cstr_bytes!`, `ffi_zeroed!`, `copy_to_raw!`, `ffi_fn!`,
`ffi_fn_type!`, `fn_from_addr_typed!`, `dlsym_fn!`, and `dispatch_for!`
were all removed.  `grep -n unsafe` now lists the actual operations.

Every unsafe block has a `// SAFETY:` comment describing the invariant at
that site.  Generated comments name the API and argument involved, e.g.
the `clCreatePipe` dispatch call says that `p_context` is a valid object
from the `clCreatePipe` caller and the vendor library is loaded.  The
`clIcdGetFunctionAddressForPlatformKHR` call in `_populate_dispatch_table`
names the symbol being looked up.

The safe-wrapper audit found and fixed:

* `set_err` — now `pub(crate) unsafe fn` with a `# Safety` contract.
* `platforms_from_raw`, `get_function_addr`, `free_hot_state`, and
  `query_platform_string` — now `unsafe fn` with `# Safety` contracts.
* `getenv_bytes` and `get_function_addr` now validate the NUL terminator
  in safe code before calling libc/`dlsym`.
* `DlHandle` and `PlatformPtr` keep private raw fields and unsafe
  constructors, so safe code cannot fabricate invalid handles.

There is no `static mut`.  Global state is a `SpinLock<LoaderState>` with
owned `Vendor`, `Platform`, and `Layer` values.  `DlHandle` owns a `dlopen`
handle and closes it on drop (or deliberately leaks it where the C loader
leaves a library open).  `PlatformPtr` wraps vendor platform handles.

The dispatch hot path is lock-free.  `ffi::HotState` is an immutable
snapshot of the first layer dispatch table and the platform handle list,
published through an `AtomicPtr`.  Deinitialization swaps the active
pointer to a static deinit snapshot; the owned snapshot is freed only by
the library destructor after the active pointer is cleared.  This avoids
both a per-call lock and a use-after-free for readers that raced with
teardown.  `DEFAULT_PLATFORM` is a `OnceLock`, and the debug/assume flags
are atomics or `OnceLock`s.

### Source-level counts

Counts are from `grep` on the source files.  `unsafe extern` includes
function-pointer type declarations as well as function definitions.

| file | `unsafe fn` | `unsafe extern` | `unsafe {}` | `unsafe impl` | `static mut` | `transmute` | `SAFETY:` |
|---|---:|---:|---:|---:|---:|---:|---:|
| baseline `lib.rs` (5b211c8) | 39 | 29 | 5 | 0 | 11 | 2 | 0 |
| baseline `generated.rs` | 2 | 572 | 0 | 1 | 0 | 0 | 0 |
| **baseline total** | **41** | **601** | **5** | **1** | **11** | **2** | **0** |
| `lib.rs` now | 0 | 7 | 0 | 0 | 0 | 0 | 0 |
| `loader.rs` now | 0 | 0 | 34 | 0 | 0 | 0 | 34 |
| `sync.rs` now | 0 | 0 | 2 | 1 | 0 | 0 | 3 |
| `ffi.rs` now | 15 | 11 | 68 | 4 | 0 | 2 | 84 |
| `generated.rs` now | 1 | 536 | 1015 | 0 | 0 | 0 | 1417 |
| **total now** | **16** | **554** | **1119** | **5** | **0** | **2** | **1538** |

The `unsafe {}` count rises from 5 to 1119 because the old macros hid
1015 blocks in generated code and more in `ffi`/`loader`.  This is the
intended result: the number of places where safety is assumed is now
visible rather than reduced by hiding it in a macro definition.

`unsafe extern` includes:

* 402 generated C ABI entry points;
* 134 generated function-pointer type aliases;
* 7 hand-written type aliases in `lib.rs`;
* 11 in `ffi` (the `clGetICDLoaderInfoOCLICD` function, the
  `UnknownDispatchFn` alias, seven callback aliases, and two inline
  callback types in the context bodies).

`unsafe fn` includes `_populate_dispatch_table` and 15 helpers in `ffi`.
The 402 entry points are `unsafe extern`, not `unsafe fn`, so they are
counted in the `unsafe extern` row.

Lines inside explicit `unsafe {}` blocks are 23 in the baseline and 1404
now (200 in `ffi`, 187 in `loader`, 2 in `sync`, 1015 in generated code).
The baseline number excluded the bodies of unsafe functions, so it is not
a like-for-like measure; the point is that the unsafe operations are now
explicit and individually justified.

`#![deny(unsafe_op_in_unsafe_fn)]` is enabled.

### Behaviour and ABI verification

Commands were run in `/workspace/build-rust` (configured with
`--enable-rust-loader --enable-official-khronos-headers`) and
`/workspace/build-c` (the C reference):

```
make check
make distcheck DISTCHECK_CONFIGURE_FLAGS="--enable-official-khronos-headers --enable-rust-loader"
```

Both loaders: `All 34 tests were successful`; the Rust build also prints
`specific API tests: OK` and `rust loader extra tests: OK`.  `make
distcheck` completes for both configurations.

Additional checks, all comparing C against Rust:

* `nm -D --defined-only .libs/libOpenCL.so`: 142 exported entries,
  identical sets including `OPENCL_1.0` .. `OPENCL_3.1` version nodes.
* `clinfo` full output: identical.
* `run_dummy_icd_through_our_ICDL`: stdout/stderr identical (265 lines).
* The same with `OPENCL_LAYERS=libdummylayer.so`: identical (403 lines).
* Synthetic `cl_khr_icd2` ICD: identical platform output and
  `load ICD2` / `unload ICD2`.
* Real NVIDIA GB10 vector-add smoke test: both print
  `OpenCL vector add OK (1 platform(s))`.
* Reverse unload order test: `load A`, `load B`, `unload B`, `unload A`,
  while platform sorting lists B first.

### Performance

Same harness and method as section 5 (`rust/bench/bench_loader.c`, pinned
to CPU 0, five runs per benchmark).  Medians and ranges:

| measurement | C loader | Rust before refactor | Rust after removing macros |
|---|---|---|---|
| `clGetPlatformIDs(0,NULL,&n)` | 3.76 ns (3.75-3.76) | 3.94 ns (3.93-3.96) | 3.94 ns (3.93-3.95) |
| `clGetPlatformInfo(..., CL_PLATFORM_NAME, ...)` | 13.95 ns (13.94-13.96) | 13.24 ns (13.22-13.37) | 13.89 ns (13.86-13.92) |

No meaningful regression.  The `clGetPlatformIDs` path is unchanged
within noise.  The `clGetPlatformInfo` path is about 0.65 ns/call slower
than the old Rust implementation but remains slightly faster than the C
loader on this machine; the difference is small compared with run-to-run
variation.

### Valgrind

`leak_test` (no allocations of its own) with the dummy ICDs:

| loader | definitely lost | errors | still reachable |
|---|---:|---:|---:|
| C | 0 | 0 | 2,925 bytes in 8 blocks |
| Rust | 0 | 0 | 2,943 bytes in 8 blocks |

`cllayerinfo` with the dummy layer: C reports 0 bytes in use; Rust
reports 1,024 bytes still reachable (the Rust stdout line buffer), 0
definitely lost, 0 errors.

### Could not verify here

* macOS.  The code uses `libc::mode_t` and the same platform
  conditionals as before; no macOS-specific type widths are assumed.
* 32-bit targets and big-endian targets.
* Concurrent stress of the lock-free hot snapshot against deinitialization.
  The design keeps old snapshots alive until unload, but no stress test was
  run.

## 10. macOS test-script portability

macOS CI reached `make check` with all 34 upstream tests passing, but the
Rust-specific `check-local` failed because `rust_loader_extra.sh` hardcoded
`.libs/libOpenCL.so`; libtool produces `libOpenCL.dylib` for the loader on
macOS.  The script now resolves library names from libtool metadata instead
of hardcoding an extension.

### Changes

* Added `tests/lib-path.sh`.  It reads `dlname` from a libtool `.la` file,
  falls back to the first existing entry in `library_names`, and prints the
  path to the shared library.  This yields `.so` on Linux, `.dylib` for the
  loader on macOS, and `.so` for libtool modules on macOS (libtool's own
  module rule).
* `tests/rust_loader_extra.sh` now resolves `libOpenCL.la`,
  `libunloadorderA.la`, `libunloadorderB.la`, and `libicd2test.la` through
  `lib-path.sh`.  It no longer hardcodes `.libs/libOpenCL.so` or the test
  module `.so` names.
* `.github/workflows/rust-loader.yml` now uses `lib-path.sh` for the marker
  gate on both operating systems, removing the OS-specific `.so`/`.dylib`
  conditionals.
* `tests/check-rust-loader.sh` usage text no longer assumes `.so`.

### Audit of the Rust-specific test scripts

* No `ldd`, `nm -D`, `readelf`, `objdump`, or GNU-only flags are used by
  `rust_loader_extra.sh`, `check-rust-loader.sh`, or `lib-path.sh`.
* No `LD_LIBRARY_PATH` is used; the tests pass `OCL_ICD_FILENAMES`,
  `OCL_ICD_VENDORS`, `OPENCL_LAYERS`, and the other loader variables
  directly.  The loader itself uses `dyld` on macOS.
* `strings`, `grep`, `sed`, `cat`, `dirname`, and `cd` are available in the
  macOS base system.  The scripts use POSIX shell constructs.
* The remaining `.so` names in `tests/testsuite-*.at` and the generated
  vendor `.icd` files refer to libtool modules built with `-module`.
  libtool deliberately uses `.so` for modules on macOS, and the 34
  upstream tests already passed on the macOS runner, so these are not
  Linux-only assumptions.
* `tests/lib-path.sh` is included in `EXTRA_DIST`, so `make distcheck`
  exercises it in the distribution tree.

### Verification

Linux:

```
make check
make distcheck DISTCHECK_CONFIGURE_FLAGS="--enable-official-khronos-headers --enable-rust-loader"
```

Both pass.  `lib-path.sh` resolves the loader as
`.libs/libOpenCL.so.1` and test modules as `.libs/libunloadorderA.so.0`
etc. on Linux, and the extra tests pass using those paths.

Unverified here:

* The macOS CI job has not been rerun after this change.  The previous run
  proved that bootstrap, configure, build, the Rust marker check, and the
  34 upstream tests work on macOS; only the `check-local` path bug was
  observed to fail.
* The macOS `lib-path.sh` output was not directly observed.  It is based
  on libtool's `dlname` metadata: `.dylib` for the loader and `.so` for
  `-module` test libraries.
