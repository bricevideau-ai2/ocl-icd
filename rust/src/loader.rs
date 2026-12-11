//! Safe loader state and discovery logic.
//!
//! All mutable global state lives in `STATE`, an `RwLock<LoaderState>`.
//! Vendor libraries, platform handles and layer chains are owned by safe
//! Rust types; the FFI boundary in `ffi` is used for the few operations that
//! must cross into C.

use std::ffi::CString;
use std::io::Write;
use std::mem::size_of;
use std::os::raw::{c_int, c_long, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Once, OnceLock};

use crate::ffi::{self, DlHandle, PlatformPtr};
use crate::sync::SpinLock;
use crate::*;

pub(crate) struct Vendor {
    pub(crate) num_platforms: cl_uint,
    pub(crate) handle: Option<DlHandle>,
    pub(crate) ext_fn_ptr: Option<clGetExtensionFunctionAddress_fn>,
}

pub(crate) struct Platform {
    pub(crate) extension_suffix: CString,
    pub(crate) vicd_index: usize,
    pub(crate) pid: PlatformPtr,
    pub(crate) ngpus: cl_uint,
    pub(crate) ncpus: cl_uint,
    pub(crate) ndevs: cl_uint,
    pub(crate) disp_data: Option<Box<_cl_disp_data>>,
    pub(crate) unloadable: cl_bool,
}

pub(crate) struct Layer {
    pub(crate) handle: Option<DlHandle>,
    pub(crate) dispatch: _cl_icd_dispatch,
    pub(crate) next: Option<Box<Layer>>,
    pub(crate) library_name: CString,
    pub(crate) layer_info_fn_ptr: Option<clGetLayerInfo_fn>,
    pub(crate) layer_deinit_fn_ptr: Option<clDeinitLayer_fn>,
}

impl Layer {
    fn deinit() -> Self {
        Self {
            handle: None,
            dispatch: deinit_dispatch,
            next: None,
            library_name: CString::new("").unwrap(),
            layer_info_fn_ptr: None,
            layer_deinit_fn_ptr: None,
        }
    }
}

pub(crate) struct LoaderState {
    pub(crate) icds: Vec<Vendor>,
    pub(crate) picds: Vec<Platform>,
    pub(crate) first_layer: Option<Box<Layer>>,
}

impl LoaderState {
    const fn new() -> Self {
        Self {
            icds: Vec::new(),
            picds: Vec::new(),
            first_layer: None,
        }
    }
}

static STATE: SpinLock<LoaderState> = SpinLock::new(LoaderState::new());

pub(crate) fn with_read_state<R>(f: impl FnOnce(&LoaderState) -> R) -> R {
    STATE.read(f)
}

pub(crate) fn with_write_state<R>(f: impl FnOnce(&mut LoaderState) -> R) -> R {
    STATE.write(f)
}

pub(crate) fn num_picds() -> usize {
    ffi::hot_state().map_or(0, |state| state.platform_ids.len())
}

pub(crate) fn platform_is_valid(pid: cl_platform_id) -> bool {
    ffi::hot_state().map_or(false, |state| {
        state
            .platform_ids
            .iter()
            .any(|platform| platform.as_raw() == pid)
    })
}

pub(crate) fn first_layer_fn<T: Copy>(
    f: impl FnOnce(&_cl_icd_dispatch) -> Option<T>,
) -> Option<T> {
    let state = ffi::hot_state()?;
    let dispatch = state.layer_dispatch.get()?;
    f(dispatch)
}

static DEFAULT_PLATFORM: OnceLock<Option<PlatformPtr>> = OnceLock::new();

pub(crate) fn default_platform_raw() -> cl_platform_id {
    // Do not cache a result before the loader has published its platforms:
    // a layer may call a dispatch entry point during initialization.
    let state = match ffi::hot_state() {
        Some(state) if !state.platform_ids.is_empty() => state,
        _ => return null_mut(),
    };
    let platform = DEFAULT_PLATFORM.get_or_init(|| {
        let mut num: c_long = 0;
        if let Some(value) = ffi::getenv_bytes(b"OCL_ICD_DEFAULT_PLATFORM\0") {
            if value.is_empty() {
                return None;
            }
            num = ffi::parse_c_long(&value)?;
        }
        if num < 0 || num >= state.platform_ids.len() as c_long {
            return None;
        }
        Some(state.platform_ids[num as usize])
    });
    platform.map_or(null_mut(), |p| p.as_raw())
}

pub(crate) fn select_platform_raw(pid: cl_platform_id) -> cl_platform_id {
    if !pid.is_null() {
        return pid;
    }
    default_platform_raw()
}

static DEBUG_MASK: AtomicI32 = AtomicI32::new(0);
static DEBUG_ONCE: Once = Once::new();
static ASSUME_ICD_EXTENSION: OnceLock<c_int> = OnceLock::new();

static INIT_ONCE: Once = Once::new();
static IN_INIT: AtomicBool = AtomicBool::new(false);
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static DEINITIALIZED: AtomicBool = AtomicBool::new(false);
static FORCE_LEGACY_TERMINATION: AtomicBool = AtomicBool::new(false);
static DISABLE_LIBRARY_UNLOADING: AtomicBool = AtomicBool::new(false);

const ASSUME_ICD_EXTENSION_UNKNOWN: c_int = -1;
const ASSUME_ICD_EXTENSION_NO: c_int = 0;
const ASSUME_ICD_EXTENSION_YES: c_int = 1;
const ASSUME_ICD_EXTENSION_YES_AND_QUIET: c_int = 2;

pub fn debug_enabled(mask: c_int) -> bool {
    DEBUG_ENABLED
        && (mask == 0 || (DEBUG_MASK.load(Ordering::Relaxed) & mask) != 0)
}

pub fn debug_trace() {
    if debug_enabled(4) {
        eprintln!("ocl-icd: Entering");
    }
}

fn debug_init_impl() {
    DEBUG_ONCE.call_once(|| {
        if let Some(value) = ffi::getenv_bytes(b"OCL_ICD_DEBUG\0") {
            let mut mask = ffi::atoi_bytes(&value);
            if value.is_empty() {
                mask = 1;
            }
            DEBUG_MASK.store(mask, Ordering::Relaxed);
        }
    });
}

fn assume_icd_extension() -> c_int {
    *ASSUME_ICD_EXTENSION.get_or_init(|| {
        match ffi::getenv_bytes(b"OCL_ICD_ASSUME_ICD_EXTENSION\0") {
            None => ASSUME_ICD_EXTENSION_NO,
            Some(value) if value.is_empty() => ASSUME_ICD_EXTENSION_NO,
            Some(value) if value == b"debug" => ASSUME_ICD_EXTENSION_YES,
            Some(_) => ASSUME_ICD_EXTENSION_YES_AND_QUIET,
        }
    })
}

fn check_true(value: &[u8]) -> bool {
    matches!(value, b"1" | b"T" | b"True" | b"true")
}

fn string_end_with(value: &[u8], suffix: &[u8]) -> bool {
    value.len() >= suffix.len() + 1 && value.ends_with(suffix)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn load_icd(state: &mut LoaderState, path: &[u8]) -> bool {
    debug!(2, "Loading ICD '{}'", String::from_utf8_lossy(path));
    match DlHandle::open(path) {
        Some(handle) => {
            debug!(2, "ICD[{}] loaded", state.icds.len());
            state.icds.push(Vendor {
                num_platforms: 0,
                handle: Some(handle),
                ext_fn_ptr: None,
            });
            true
        }
        None => {
            match ffi::dlerror_message() {
                Some(err) => debug!(1, "error while dlopening the IDL: '{}' => skipping ICD", err),
                None => debug!(1, "error while dlopening the IDL: unknown error => skipping ICD"),
            }
            false
        }
    }
}

fn open_driver(state: &mut LoaderState, dir_path: Option<&[u8]>, file_path: &[u8]) -> bool {
    let mut path = Vec::new();
    if let Some(dir) = dir_path {
        path.extend_from_slice(dir);
        path.push(b'/');
    }
    path.extend_from_slice(file_path);
    debug!(2, "Considering file '{}'", String::from_utf8_lossy(&path));
    match ffi::read_first_line(&path) {
        Some(line) => load_icd(state, &line),
        None => false,
    }
}

/// Query a platform string from a vendor.
///
/// # Safety
/// `plt_info` must be the vendor's clGetPlatformInfo entry point and `pid`
/// must be a platform handle returned by that vendor.
fn query_platform_string(
    plt_info: clGetPlatformInfo_fn,
    pid: PlatformPtr,
    param: cl_platform_info,
    sname: &str,
) -> Option<Vec<u8>> {
    let mut size: usize = 0;
    // SAFETY: plt_info is the vendor's clGetPlatformInfo entry point, pid is
    // a valid platform handle, and size is a valid out-parameter.
    let error = unsafe { plt_info(pid.as_raw(), param, 0, null_mut(), &mut size) };
    if error != CL_SUCCESS {
        debug!(1, "Error {} while requesting {} in platform {:p}", error, sname, pid.as_raw());
        return None;
    }
    let mut value = vec![0u8; size.max(1)];
    // SAFETY: plt_info is the vendor's clGetPlatformInfo entry point, pid is
    // a valid platform handle, and value has room for the size reported by
    // the first query.
    let error = unsafe {
        plt_info(
            pid.as_raw(),
            param,
            size,
            value.as_mut_ptr() as *mut c_void,
            null_mut(),
        )
    };
    if error != CL_SUCCESS {
        debug!(1, "Error {} while requesting {} in platform {:p}", error, sname, pid.as_raw());
        return None;
    }
    Some(value)
}

fn cstring_from_vendor(bytes: &[u8]) -> CString {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    CString::new(&bytes[..end]).unwrap_or_else(|_| CString::new("").unwrap())
}

fn count_devices(platform: &mut Platform) {
    platform.ngpus = 0;
    platform.ncpus = 0;
    platform.ndevs = 0;
    let dispatch = ffi::dispatch_for_platform(platform.pid);
    // SAFETY: dispatch is the platform's dispatch table, obtained from a
    // valid PlatformPtr; the vendor library is loaded.
    let get_device_ids = unsafe { (*dispatch).clGetDeviceIDs.unwrap() };
    // SAFETY: get_device_ids is the vendor's clGetDeviceIDs entry point,
    // platform.pid is valid, and ngpus is a valid out-parameter.
    let mut error = unsafe {
        get_device_ids(
            platform.pid.as_raw(),
            CL_DEVICE_TYPE_GPU,
            0,
            null_mut(),
            &mut platform.ngpus,
        )
    };
    if error != CL_SUCCESS && error != CL_DEVICE_NOT_FOUND {
        debug!(1, "Error {} while counting GPU devices in platform {:p}", error, platform.pid.as_raw());
    }
    // SAFETY: get_device_ids is the vendor's clGetDeviceIDs entry point,
    // platform.pid is valid, and ncpus is a valid out-parameter.
    error = unsafe {
        get_device_ids(
            platform.pid.as_raw(),
            CL_DEVICE_TYPE_CPU,
            0,
            null_mut(),
            &mut platform.ncpus,
        )
    };
    if error != CL_SUCCESS && error != CL_DEVICE_NOT_FOUND {
        debug!(1, "Error {} while counting CPU devices in platform {:p}", error, platform.pid.as_raw());
    }
    // SAFETY: get_device_ids is the vendor's clGetDeviceIDs entry point,
    // platform.pid is valid, and ndevs is a valid out-parameter.
    error = unsafe {
        get_device_ids(
            platform.pid.as_raw(),
            CL_DEVICE_TYPE_ALL,
            0,
            null_mut(),
            &mut platform.ndevs,
        )
    };
    if error != CL_SUCCESS && error != CL_DEVICE_NOT_FOUND {
        debug!(1, "Error {} while counting ALL devices in platform {:p}", error, platform.pid.as_raw());
    }
}

fn sort_platforms(state: &mut LoaderState) {
    let npicds = state.picds.len();
    debug!(1, "Nb platefroms: {}", npicds);
    if npicds <= 1 {
        return;
    }
    let sort = ffi::getenv_bytes(b"OCL_ICD_PLATFORM_SORT\0");
    if let Some(ref value) = sort {
        if value == b"none" {
            debug!(2, "Platform not sorted");
            return;
        }
        if value != b"devices" {
            debug!(1, "Unknown platform sort algorithm requested: {}", String::from_utf8_lossy(value));
            debug!(1, "Switching do the 'devices' algorithm");
        }
    }
    debug!(2, "Platform sorted by GPU, CPU, DEV");
    for platform in state.picds.iter_mut() {
        count_devices(platform);
    }
    state.picds.sort_by(|a, b| {
        b.ngpus
            .cmp(&a.ngpus)
            .then(b.ncpus.cmp(&a.ncpus))
            .then(b.ndevs.cmp(&a.ndevs))
    });
}

fn find_and_check_platforms(state: &mut LoaderState, num_icds: usize) {
    let mut valid_vendors: Vec<Vendor> = Vec::new();
    let mut num_valid_icds: usize = 0;
    for i in 0..num_icds {
        debug!(2, "Checking ICD {}/{}", i, num_icds);
        let mut handle = match state.icds[i].handle.take() {
            Some(handle) => handle,
            None => continue,
        };
        // SAFETY: ext_fn is the vendor's clGetExtensionFunctionAddress
        // entry point (or null for the first lookup), and the requested
        // symbol's declared signature matches the type alias.
        let ext_fn = unsafe {
            ffi::fn_from_addr::<clGetExtensionFunctionAddress_fn>(ffi::get_function_addr(
                &handle,
                None,
                b"clGetExtensionFunctionAddress\0",
            ))
        };
        // SAFETY: ext_fn is the vendor's clGetExtensionFunctionAddress
        // entry point (or null), and clIcdGetPlatformIDsKHR_fn is the
        // declared signature of the requested symbol.
        let plt_fn = unsafe {
            ffi::fn_from_addr::<clIcdGetPlatformIDsKHR_fn>(ffi::get_function_addr(
                &handle,
                ext_fn,
                b"clIcdGetPlatformIDsKHR\0",
            ))
        };
        if ext_fn.is_none() || plt_fn.is_none() {
            debug!(1, "Missing symbols in ICD, skipping it");
            handle.leak();
            continue;
        }
        // SAFETY: ext_fn is the vendor's clGetExtensionFunctionAddress
        // entry point (or null), and clGetPlatformInfo_fn is the declared
        // signature of the requested symbol.
        let mut plt_info = unsafe {
            ffi::fn_from_addr::<clGetPlatformInfo_fn>(ffi::get_function_addr(
                &handle,
                ext_fn,
                b"clGetPlatformInfo\0",
            ))
        };
        if plt_info.is_none() {
            match assume_icd_extension() {
                ASSUME_ICD_EXTENSION_NO => {
                    debug!(1, "Missing 'clGetPlatformInfo' symbol in ICD, skipping it (use OCL_ICD_ASSUME_ICD_EXTENSION to ignore this check)");
                    handle.leak();
                    continue;
                }
                ASSUME_ICD_EXTENSION_YES => {
                    debug!(2, "Missing 'clGetPlatformInfo' symbol in ICD, but still continuing due to OCL_ICD_ASSUME_ICD_EXTENSION");
                }
                _ => {}
            }
        }
        let mut num_platforms: cl_uint = 0;
        // SAFETY: plt_fn is the vendor's clIcdGetPlatformIDsKHR entry point
        // and num_platforms is a valid out-parameter.
        let error = unsafe { plt_fn.unwrap()(0, null_mut(), &mut num_platforms) };
        if error != CL_SUCCESS || num_platforms == 0 {
            debug!(2, "No platform in ICD, skipping it");
            handle.leak();
            continue;
        }
        let mut raw_platforms = vec![null_mut(); num_platforms as usize];
        // SAFETY: plt_fn is the vendor's clIcdGetPlatformIDsKHR entry point
        // and raw_platforms has room for num_platforms handles.
        let error = unsafe {
            plt_fn.unwrap()(
                num_platforms,
                raw_platforms.as_mut_ptr(),
                null_mut(),
            )
        };
        if error != CL_SUCCESS {
            debug!(1, "Error in loading ICD platforms, skipping ICD");
            handle.leak();
            continue;
        }
        // SAFETY: raw_platforms was filled by the vendor's
        // clIcdGetPlatformIDsKHR with num_platforms valid handles.
        let platforms = unsafe { ffi::platforms_from_raw(&raw_platforms) };
        // SAFETY: ext_fn is the vendor's clGetExtensionFunctionAddress
        // entry point (or null), and the type alias is the declared
        // signature of the requested symbol.
        let pltfn_fn = unsafe {
            ffi::fn_from_addr::<clIcdGetFunctionAddressForPlatformKHR_fn>(
                ffi::get_function_addr(
                    &handle,
                    ext_fn,
                    b"clIcdGetFunctionAddressForPlatformKHR\0",
                ),
            )
        };
        // SAFETY: ext_fn is the vendor's clGetExtensionFunctionAddress
        // entry point (or null), and the type alias is the declared
        // signature of the requested symbol.
        let spltdd_fn = unsafe {
            ffi::fn_from_addr::<clIcdSetPlatformDispatchDataKHR_fn>(
                ffi::get_function_addr(
                    &handle,
                    ext_fn,
                    b"clIcdSetPlatformDispatchDataKHR\0",
                ),
            )
        };
        let mut num_valid_platforms: cl_uint = 0;
        for (j, pid) in platforms.into_iter().enumerate() {
            debug!(2, "Checking platform {}", j);
            let mut platform = Platform {
                extension_suffix: CString::new("").unwrap(),
                vicd_index: num_valid_icds,
                pid,
                ngpus: 0,
                ncpus: 0,
                ndevs: 0,
                disp_data: None,
                unloadable: 0,
            };
            if ffi::khr_icd2_has_tag(pid) {
                if pltfn_fn.is_none() {
                    debug!(1, "Found icd 2 platform, but it is missing clIcdGetFunctionAddressForPlatformKHR, skipping it");
                    continue;
                }
                if spltdd_fn.is_none() {
                    debug!(1, "Found icd 2 platform, but it is missing clIcdSetPlatformDispatchDataKHR, skipping it");
                    continue;
                }
                if !ffi::khr_icd2_has_unload_compiler_tag(pid) {
                    debug!(1, "Found icd 2 platform, but it is missing clUnloadCompiler tag, skipping it");
                    continue;
                }
                let mut data = Box::new(_cl_disp_data {
                    dispatch: _cl_icd_dispatch::zeroed(),
                });
                // SAFETY: pltfn_fn is the vendor's
                // clIcdGetFunctionAddressForPlatformKHR entry point and pid
                // is a platform handle returned by that vendor.
                unsafe {
                    _populate_dispatch_table(pid, pltfn_fn.unwrap(), &mut data.dispatch)
                };
                // SAFETY: spltdd_fn is the vendor's
                // clIcdSetPlatformDispatchDataKHR entry point, pid is a
                // valid platform handle, and data is the dispatch-data
                // allocation owned by this platform.
                unsafe {
                    spltdd_fn.unwrap()(
                        pid.as_raw(),
                        &mut *data as *mut _cl_disp_data as *mut c_void,
                    )
                };
                platform.disp_data = Some(data);
                debug!(2, "Found icd 2 platform, using loader managed dispatch");
            }
            if plt_info.is_none() {
                let dispatch = ffi::dispatch_for_platform(pid);
                // SAFETY: dispatch is the platform's dispatch table, obtained
                // from a valid PlatformPtr; the vendor library is loaded.
                plt_info = unsafe { (*dispatch).clGetPlatformInfo };
                if plt_info.is_none() {
                    debug!(1, "Missing clGetPlatformInfo even in ICD dispatch table, skipping it");
                    continue;
                }
            }
            match assume_icd_extension() {
                ASSUME_ICD_EXTENSION_NO => {
                    // SAFETY: plt_info is the vendor's clGetPlatformInfo
                    // entry point and pid is a platform handle returned by
                    // that vendor.
                    let param = match unsafe {
                        query_platform_string(
                            plt_info.unwrap(),
                            pid,
                            CL_PLATFORM_EXTENSIONS,
                            "extensions",
                        )
                    } {
                        Some(param) => param,
                        None => {
                            debug!(1, "Skipping platform {}", j);
                            continue;
                        }
                    };
                    let end = param.iter().position(|&b| b == 0).unwrap_or(param.len());
                    let extensions = &param[..end];
                    let has_icd = find_subslice(extensions, b"cl_khr_icd");
                    let has_unloadable =
                        find_subslice(extensions, b"cl_khr_icd_unloadable");
                    if !has_icd {
                        debug!(1, "Missing khr extension in platform {}, skipping it", j);
                        continue;
                    }
                    if has_unloadable {
                        // SAFETY: plt_info is the vendor's clGetPlatformInfo
                        // entry point, pid is valid, and unloadable points to
                        // a cl_bool-sized writable allocation.
                        unsafe {
                            plt_info.unwrap()(
                                pid.as_raw(),
                                CL_PLATFORM_UNLOADABLE_KHR,
                                size_of::<cl_bool>(),
                                &mut platform.unloadable as *mut cl_bool as *mut c_void,
                                null_mut(),
                            )
                        };
                    }
                }
                ASSUME_ICD_EXTENSION_YES => {
                    debug!(2, "Assuming cl_khr_icd extension without checking for it");
                }
                _ => {}
            }
            // SAFETY: plt_info is the vendor's clGetPlatformInfo entry point
            // and pid is a platform handle returned by that vendor.
            let suffix = match unsafe {
                query_platform_string(
                    plt_info.unwrap(),
                    pid,
                    CL_PLATFORM_ICD_SUFFIX_KHR,
                    "suffix",
                )
            } {
                Some(suffix) => suffix,
                None => {
                    debug!(1, "Skipping platform {}", j);
                    continue;
                }
            };
            platform.extension_suffix = cstring_from_vendor(&suffix);
            debug!(8, "Extension suffix: {}", platform.extension_suffix.to_string_lossy());
            state.picds.push(platform);
            num_valid_platforms += 1;
        }
        if num_valid_platforms != 0 {
            valid_vendors.push(Vendor {
                num_platforms: num_valid_platforms,
                handle: Some(handle),
                ext_fn_ptr: ext_fn,
            });
            num_valid_icds += 1;
        } else {
            handle.close();
        }
    }
    // The C loader leaves handles of skipped ICDs open.  Preserve that
    // behaviour rather than closing them during cleanup.
    for vendor in state.icds.iter_mut() {
        if let Some(mut handle) = vendor.handle.take() {
            handle.leak();
        }
    }
    state.icds = valid_vendors;
    sort_platforms(state);
}

fn init_layer(state: &mut LoaderState, layer_path: &[u8]) {
    if layer_path.is_empty() {
        return;
    }
    debug!(2, "Considering file '{}'", String::from_utf8_lossy(layer_path));
    let mut handle = match DlHandle::open(layer_path) {
        Some(handle) => handle,
        None => {
            debug!(1, "Layer: {} could not be loaded", String::from_utf8_lossy(layer_path));
            return;
        }
    };
    let mut current = state.first_layer.as_deref();
    while let Some(layer) = current {
        if layer
            .handle
            .as_ref()
            .map_or(false, |h| h.as_raw() == handle.as_raw())
        {
            debug!(1, "Layer: {} already loaded", String::from_utf8_lossy(layer_path));
            handle.close();
            return;
        }
        current = layer.next.as_deref();
    }
    // SAFETY: handle is a live dlopen handle for the layer; clGetLayerInfo
    // is a NUL-terminated symbol name and clGetLayerInfo_fn is its declared
    // signature.
    let layer_info = unsafe { handle.dlsym_typed::<clGetLayerInfo_fn>(b"clGetLayerInfo\0") };
    if layer_info.is_none() {
        handle.close();
        debug!(1, "Layer: {} was rejected", String::from_utf8_lossy(layer_path));
        return;
    }
    let mut init_layer_fn: Option<clInitLayer_fn> = None;
    let mut init_layer_with_properties_fn: Option<clInitLayerWithProperties_fn> = None;
    let mut deinit_layer_fn: Option<clDeinitLayer_fn> = None;
    if FORCE_LEGACY_TERMINATION.load(Ordering::Acquire) {
        // SAFETY: handle is a live dlopen handle for the layer; clInitLayer
        // is a NUL-terminated symbol name and clInitLayer_fn is its declared
        // signature.
        init_layer_fn = unsafe { handle.dlsym_typed::<clInitLayer_fn>(b"clInitLayer\0") };
        if init_layer_fn.is_none() {
            handle.close();
            debug!(1, "Layer: {} was rejected", String::from_utf8_lossy(layer_path));
            return;
        }
    } else {
        // SAFETY: handle is a live dlopen handle for the layer;
        // clInitLayerWithProperties is a NUL-terminated symbol name and
        // clInitLayerWithProperties_fn is its declared signature.
        init_layer_with_properties_fn = unsafe {
            handle.dlsym_typed::<clInitLayerWithProperties_fn>(
                b"clInitLayerWithProperties\0",
            )
        };
        if init_layer_with_properties_fn.is_none() {
            handle.close();
            debug!(1, "Layer: {} was rejected", String::from_utf8_lossy(layer_path));
            return;
        }
        deinit_layer_fn =
            // SAFETY: handle is a live dlopen handle for the layer;
            // clDeinitLayer is a NUL-terminated symbol name and
            // clDeinitLayer_fn is its declared signature.
            unsafe { handle.dlsym_typed::<clDeinitLayer_fn>(b"clDeinitLayer\0") };
    }
    let mut layer_version: cl_layer_api_version = 0;
    // SAFETY: layer_info is the layer's clGetLayerInfo entry point and
    // layer_version is a valid cl_layer_api_version out-parameter.
    let err = unsafe {
        layer_info.unwrap()(
            CL_LAYER_API_VERSION,
            size_of::<cl_layer_api_version>(),
            &mut layer_version as *mut cl_layer_api_version as *mut c_void,
            null_mut(),
        )
    };
    if err != CL_SUCCESS {
        handle.close();
        debug!(1, "Layer: {} api version could not be queried", String::from_utf8_lossy(layer_path));
        return;
    }
    if layer_version != CL_LAYER_API_VERSION_100 {
        handle.close();
        debug!(1, "Layer: {} api version not supported", String::from_utf8_lossy(layer_path));
        return;
    }
    let target_dispatch: *const _cl_icd_dispatch = match state.first_layer.as_deref() {
        Some(layer) => &layer.dispatch,
        None => &master_dispatch,
    };
    let mut layer_dispatch: *const _cl_icd_dispatch = null();
    let mut layer_dispatch_num_entries: cl_uint = 0;
    let err = if FORCE_LEGACY_TERMINATION.load(Ordering::Acquire) {
        // SAFETY: init_layer_fn is the layer's clInitLayer entry point;
        // target_dispatch is the loader's dispatch table, and the two
        // out-parameters are valid.
        unsafe {
            init_layer_fn.unwrap()(
                (OCL_ICD_LAST_FUNCTION + 1) as cl_uint,
                target_dispatch,
                &mut layer_dispatch_num_entries,
                &mut layer_dispatch,
            )
        }
    } else {
        // SAFETY: init_layer_with_properties_fn is the layer's
        // clInitLayerWithProperties entry point; target_dispatch is the
        // loader's dispatch table, the out-parameters are valid, and a null
        // properties list is accepted by the layer interface.
        unsafe {
            init_layer_with_properties_fn.unwrap()(
                (OCL_ICD_LAST_FUNCTION + 1) as cl_uint,
                target_dispatch,
                &mut layer_dispatch_num_entries,
                &mut layer_dispatch,
                null(),
            )
        }
    };
    if err != CL_SUCCESS || layer_dispatch.is_null() || layer_dispatch_num_entries == 0 {
        handle.close();
        debug!(1, "Layer: {} could not be initialized", String::from_utf8_lossy(layer_path));
        return;
    }
    let limit = (layer_dispatch_num_entries as usize).min(OCL_ICD_LAST_FUNCTION + 1);
    // SAFETY: target_dispatch points to master_dispatch or the previous
    // layer's dispatch table, both owned by loader state and valid for the
    // duration of layer initialization.
    let mut dispatch = unsafe { &*target_dispatch }.clone();
    // SAFETY: layer_dispatch was returned by the layer's clInitLayer and is
    // valid for the number of entries reported by the layer; limit is clamped
    // to the loader's dispatch table size.
    dispatch.overlay_entries(unsafe { &*layer_dispatch }, limit);
    let name_len = layer_path
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(layer_path.len());
    let library_name = CString::new(&layer_path[..name_len])
        .unwrap_or_else(|_| CString::new("").unwrap());
    let mut new_layer = Box::new(Layer {
        handle: Some(handle),
        dispatch,
        next: None,
        library_name,
        layer_info_fn_ptr: layer_info,
        layer_deinit_fn_ptr: deinit_layer_fn,
    });
    new_layer.next = state.first_layer.take();
    state.first_layer = Some(new_layer);
}

fn init_system_layers(state: &mut LoaderState) {
    let layer_path = match ffi::getenv_bytes(b"OPENCL_LAYER_PATH\0") {
        Some(value) if !value.is_empty() => {
            debug!(8, "OPENCL_LAYER_PATH set to '{}', using it", String::from_utf8_lossy(&value));
            value
        }
        _ => {
            let path = ETC_OPENCL_LAYERS[..ETC_OPENCL_LAYERS.len() - 1].to_vec();
            debug!(8, "OPENCL_LAYER_PATH unset or empty. Using hard-coded path '{}'", String::from_utf8_lossy(&path));
            path
        }
    };
    let (exists, is_dir) = ffi::stat_path(&layer_path);
    if !exists {
        debug!(1, "Cannot stat '{}'. Aborting", String::from_utf8_lossy(&layer_path));
        return;
    }
    if !is_dir {
        debug!(1, "'{}' is not a directory. Aborting", String::from_utf8_lossy(&layer_path));
        return;
    }
    let names = match ffi::read_dir_names(&layer_path) {
        Some(names) => names,
        None => return,
    };
    let mut paths: Vec<Vec<u8>> = names
        .into_iter()
        .filter(|name| string_end_with(name, b".lay"))
        .map(|name| {
            let mut path = Vec::with_capacity(layer_path.len() + name.len() + 1);
            path.extend_from_slice(&layer_path);
            path.push(b'/');
            path.extend_from_slice(&name);
            path
        })
        .collect();
    if paths.is_empty() {
        return;
    }
    paths.sort_by(|a, b| ffi::strcoll_compare(a, b));
    for path in paths {
        if let Some(line) = ffi::read_first_line(&path) {
            init_layer(state, &line);
        }
    }
}

fn init_layers(state: &mut LoaderState) {
    init_system_layers(state);
    if let Some(layers) = ffi::getenv_bytes(b"OPENCL_LAYERS\0") {
        let mut start = 0usize;
        for (i, &b) in layers.iter().enumerate() {
            if b == b':' {
                init_layer(state, &layers[start..i]);
                start = i + 1;
            }
        }
        init_layer(state, &layers[start..]);
    }
}

fn abort_init(state: &mut LoaderState, close_handles: bool) {
    if close_handles {
        state.icds.clear();
    } else {
        for vendor in state.icds.iter_mut() {
            if let Some(mut handle) = vendor.handle.take() {
                handle.leak();
            }
        }
        state.icds.clear();
    }
    state.picds.clear();
}

fn init_cl_icd(state: &mut LoaderState) {
    debug_init_impl();
    let force_legacy = ffi::getenv_bytes(b"OCL_ICD_FORCE_LEGACY_TERMINATION\0")
        .map(|v| check_true(&v))
        .unwrap_or(false);
    let disable_unloading = ffi::getenv_bytes(b"OCL_ICD_DISABLE_DYNAMIC_LIBRARY_UNLOADING\0")
        .map(|v| check_true(&v))
        .unwrap_or(false);
    FORCE_LEGACY_TERMINATION.store(force_legacy, Ordering::Release);
    DISABLE_LIBRARY_UNLOADING.store(disable_unloading, Ordering::Release);

    *state = LoaderState::new();

    let icd_filenames = ffi::getenv_bytes(b"OCL_ICD_FILENAMES\0");
    if let Some(ref names) = icd_filenames {
        debug!(8, "OCL_ICD_FILENAMES set to '{}', using it", String::from_utf8_lossy(names));
        if !names.is_empty() {
            for name in names.split(|&b| b == b':') {
                load_icd(state, name);
            }
        }
    }

    let vendor_path = match ffi::getenv_bytes(b"OPENCL_VENDOR_PATH\0") {
        Some(value) if !value.is_empty() => {
            debug!(8, "OPENCL_VENDOR_PATH set to '{}', using it", String::from_utf8_lossy(&value));
            value
        }
        _ => {
            let path = ETC_OPENCL_VENDORS[..ETC_OPENCL_VENDORS.len() - 1].to_vec();
            debug!(8, "OPENCL_VENDOR_PATH unset or empty. Using hard-coded path '{}'", String::from_utf8_lossy(&path));
            path
        }
    };
    let mut is_dir = false;
    let dir_path = match ffi::getenv_bytes(b"OCL_ICD_VENDORS\0") {
        Some(value) if !value.is_empty() => value,
        _ => {
            is_dir = true;
            vendor_path.clone()
        }
    };
    if !is_dir {
        let (_exists, dir) = ffi::stat_path(&dir_path);
        if dir {
            is_dir = true;
        }
    }
    if !is_dir {
        debug!(2, "Only loading '{}' as an ICD", String::from_utf8_lossy(&dir_path));
        if string_end_with(&dir_path, b".icd") {
            let before = state.icds.len();
            if !dir_path.contains(&b'/') {
                open_driver(state, Some(&vendor_path), &dir_path);
            }
            if state.icds.len() == before {
                open_driver(state, None, &dir_path);
            }
        } else {
            load_icd(state, &dir_path);
        }
    } else {
        debug!(2, "Reading icd list from '{}'", String::from_utf8_lossy(&dir_path));
        let names = match ffi::read_dir_names(&dir_path) {
            Some(names) => names,
            None => {
                debug!(1, "Cannot open '{}' as a directory", String::from_utf8_lossy(&dir_path));
                abort_init(state, true);
                return;
            }
        };
        for name in names {
            if string_end_with(&name, b".icd") {
                open_driver(state, Some(&dir_path), &name);
            }
        }
    }
    if state.icds.is_empty() {
        abort_init(state, true);
        return;
    }
    let num_icds = state.icds.len();
    find_and_check_platforms(state, num_icds);
    if state.icds.is_empty() {
        abort_init(state, false);
        return;
    }
    debug!(1, "{} valid vendor(s)!", state.icds.len());
    init_layers(state);
}

pub(crate) fn clUnloadCompiler_body() -> cl_int {
    CL_SUCCESS
}

pub(crate) fn _initClIcd_no_inline() {
    if INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    if IN_INIT.load(Ordering::Acquire) {
        return;
    }
    INIT_ONCE.call_once(|| {
        IN_INIT.store(true, Ordering::Release);
        // Build the loader state without holding the global lock: vendor
        // entry points called during discovery may re-enter the loader.
        let mut state = LoaderState::new();
        init_cl_icd(&mut state);
        let layer_dispatch = match state.first_layer.as_deref() {
            Some(layer) => ffi::LayerDispatch::Owned(Box::new(layer.dispatch)),
            None => ffi::LayerDispatch::None,
        };
        let platform_ids = state.picds.iter().map(|p| p.pid).collect();
        ffi::publish_hot_state(layer_dispatch, platform_ids);
        let old_state = with_write_state(|global| std::mem::replace(global, state));
        drop(old_state);
        IN_INIT.store(false, Ordering::Release);
    });
    INITIALIZED.store(true, Ordering::Release);
}

pub(crate) fn _deinitClIcd_no_inline() {
    if DEINITIALIZED.swap(true, Ordering::SeqCst) {
        return;
    }
    if IN_INIT.load(Ordering::Acquire) {
        // A vendor called exit() while discovery was on the stack.
        return;
    }
    if FORCE_LEGACY_TERMINATION.load(Ordering::Acquire) {
        debug!(2, "Loader termination disabled");
        return;
    }
    debug!(2, "Terminating loader");
    // Take ownership of the state without holding the lock across calls into
    // vendor or layer code.
    let (head_layer, mut icds, mut platforms) = STATE.write(|state| {
        let head = state.first_layer.take();
        state.first_layer = Some(Box::new(Layer::deinit()));
        (
            head,
            std::mem::take(&mut state.icds),
            std::mem::take(&mut state.picds),
        )
    });

    ffi::activate_deinit_hot_state();
    debug!(2, "Unloading layers");
    let mut current = head_layer;
    while let Some(mut layer) = current {
        if let Some(deinit) = layer.layer_deinit_fn_ptr {
            // SAFETY: deinit is the layer's clDeinitLayer entry point, if
            // the layer provided one.
            let err = unsafe { deinit() };
            if err != CL_SUCCESS {
                debug!(1, "Layer deinit returned error");
            }
        }
        if let Some(mut handle) = layer.handle.take() {
            if DISABLE_LIBRARY_UNLOADING.load(Ordering::Acquire) {
                handle.leak();
            } else {
                handle.close();
            }
        }
        current = layer.next.take();
    }

    debug!(2, "Unloading icds");
    for platform in platforms.drain(..) {
        if platform.unloadable != 0 && platform.vicd_index < icds.len() {
            icds[platform.vicd_index].num_platforms = icds[platform.vicd_index]
                .num_platforms
                .wrapping_sub(1);
        }
    }
    // Unload in reverse order of loading.  Platform sorting only permutes
    // `picds`, so it cannot affect this order.
    for vendor in icds.iter_mut().rev() {
        if let Some(mut handle) = vendor.handle.take() {
            if vendor.num_platforms == 0
                && !DISABLE_LIBRARY_UNLOADING.load(Ordering::Acquire)
            {
                handle.close();
            } else {
                // The C loader leaves non-unloadable vendors and vendors
                // whose libraries are still referenced loaded.
                handle.leak();
            }
        }
    }
}

/// Final teardown used by the library destructor.
pub(crate) fn _destroyClIcd() {
    _deinitClIcd_no_inline();
    // Drop the remaining owned state without holding the lock: dropping a
    // DlHandle calls dlclose, whose destructors may call into the loader.
    let (first_layer, icds, picds) = with_write_state(|state| {
        (
            state.first_layer.take(),
            std::mem::take(&mut state.icds),
            std::mem::take(&mut state.picds),
        )
    });
    drop(first_layer);
    drop(icds);
    drop(picds);
    // SAFETY: this is the library destructor; no further API calls can
    // occur after it returns, and no other thread is in the loader.
    unsafe { ffi::free_hot_state() };
}

/// Entry point used by the small C `cllayerinfo` launcher.
#[no_mangle]
pub extern "C" fn ocl_icd_rust_cllayerinfo() -> c_int {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    let out_backup = ffi::silence_fd(1);
    let err_backup = ffi::silence_fd(2);
    _initClIcd_no_inline();
    ffi::restore_fd(1, out_backup);
    ffi::restore_fd(2, err_backup);

    let layers = with_read_state(|state| {
        let mut layers = Vec::new();
        let mut layer = state.first_layer.as_deref();
        while let Some(current) = layer {
            layers.push((
                current.library_name.to_string_lossy().into_owned(),
                current.layer_info_fn_ptr,
            ));
            layer = current.next.as_deref();
        }
        layers
    });
    for (name, info) in layers {
        println!("{}:", name);
        if let Some(info) = info {
            let mut api_version: cl_layer_api_version = 0;
            // SAFETY: info is the layer's clGetLayerInfo entry point and
            // api_version is a valid cl_layer_api_version out-parameter.
            let error = unsafe {
                info(
                    CL_LAYER_API_VERSION,
                    size_of::<cl_layer_api_version>(),
                    &mut api_version as *mut cl_layer_api_version as *mut c_void,
                    null_mut(),
                )
            };
            if error == CL_SUCCESS {
                println!("\tCL_LAYER_API_VERSION: {}", api_version);
            }
            let mut size: usize = 0;
            // SAFETY: info is the layer's clGetLayerInfo entry point and size
            // is a valid usize out-parameter.
            let error = unsafe { info(CL_LAYER_NAME, 0, null_mut(), &mut size) };
            if error == CL_SUCCESS {
                let mut buffer = vec![0u8; size.max(1)];
                // SAFETY: info is the layer's clGetLayerInfo entry point and
                // buffer has room for the size reported by the first query.
                let error = unsafe {
                    info(
                        CL_LAYER_NAME,
                        size,
                        buffer.as_mut_ptr() as *mut c_void,
                        null_mut(),
                    )
                };
                if error == CL_SUCCESS {
                    let end = buffer
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(buffer.len());
                    let cname = CString::new(&buffer[..end]).unwrap();
                    println!("\tCL_LAYER_NAME: {}", cname.to_string_lossy());
                }
            }
        }
    }

    let _ = std::io::stdout().flush();
    let out_backup = ffi::silence_fd(1);
    let err_backup = ffi::silence_fd(2);
    _deinitClIcd_no_inline();
    ffi::restore_fd(1, out_backup);
    ffi::restore_fd(2, err_backup);
    0
}
