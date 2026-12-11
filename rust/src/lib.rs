#![allow(
    non_snake_case, non_camel_case_types, non_upper_case_globals,
    dead_code, unused_variables, unused_assignments, unused_unsafe,
    improper_ctypes, clippy::missing_safety_doc
)]

//! A Rust port of the ocl-icd OpenCL ICD loader.
//!
//! The public entry points and the dispatch table layout are generated from
//! `ocl_interface.yaml` by `rust/gen_rust.rb`, using the same database as the
//! C implementation.  The loader logic in this file mirrors
//! `ocl_icd_loader.c`.

use std::ffi::{CStr, CString};
use std::io::Write;
use std::mem::{size_of, transmute_copy};
use std::os::raw::{c_char, c_int, c_long, c_uint, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

include!(concat!(env!("OUT_DIR"), "/config.rs"));

pub type cl_int = i32;
pub type cl_uint = u32;
pub type cl_ulong = u64;
pub type cl_bool = cl_uint;
pub type cl_platform_info = cl_uint;
pub type cl_device_type = cl_ulong;
pub type cl_icdl_info = cl_uint;
pub type cl_layer_info = cl_uint;
pub type cl_layer_api_version = cl_uint;
pub type cl_layer_properties = isize;

pub const CL_SUCCESS: cl_int = 0;
pub const CL_DEVICE_NOT_FOUND: cl_int = -1;
pub const CL_INVALID_VALUE: cl_int = -30;
pub const CL_INVALID_DEVICE_TYPE: cl_int = -31;
pub const CL_INVALID_PLATFORM: cl_int = -32;
pub const CL_INVALID_DEVICE: cl_int = -33;
pub const CL_INVALID_CONTEXT: cl_int = -34;
pub const CL_INVALID_COMMAND_QUEUE: cl_int = -36;
pub const CL_INVALID_MEM_OBJECT: cl_int = -38;
pub const CL_INVALID_SAMPLER: cl_int = -41;
pub const CL_INVALID_PROGRAM: cl_int = -44;
pub const CL_INVALID_KERNEL: cl_int = -48;
pub const CL_INVALID_EVENT: cl_int = -58;
pub const CL_INVALID_OPERATION: cl_int = -59;
pub const CL_PLATFORM_NOT_FOUND_KHR: cl_int = -1001;

pub const CL_PLATFORM_EXTENSIONS: cl_platform_info = 0x0904;
pub const CL_PLATFORM_ICD_SUFFIX_KHR: cl_platform_info = 0x0920;
pub const CL_PLATFORM_UNLOADABLE_KHR: cl_platform_info = 0x0921;
pub const CL_CONTEXT_PLATFORM: isize = 0x1084;
pub const CL_DEVICE_TYPE_CPU: cl_device_type = 1 << 1;
pub const CL_DEVICE_TYPE_GPU: cl_device_type = 1 << 2;
pub const CL_DEVICE_TYPE_ALL: cl_device_type = 0xFFFF_FFFF;

pub const CL_LAYER_API_VERSION: cl_layer_info = 0x4240;
pub const CL_LAYER_NAME: cl_layer_info = 0x4241;
pub const CL_LAYER_API_VERSION_100: cl_layer_api_version = 100;

pub const CL_ICD2_TAG_KHR: usize = if usize::BITS == 32 {
    0x434C_3331
} else {
    0x4F50_454E_434C_3331
};

#[repr(C)]
pub struct _cl_platform_id {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_device_id {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_context {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_command_queue {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_mem {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_program {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_kernel {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_event {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}
#[repr(C)]
pub struct _cl_sampler {
    pub dispatch: *mut _cl_icd_dispatch,
    pub disp_data: *mut _cl_disp_data,
}

pub type cl_platform_id = *mut _cl_platform_id;
pub type cl_device_id = *mut _cl_device_id;
pub type cl_context = *mut _cl_context;
pub type cl_command_queue = *mut _cl_command_queue;
pub type cl_mem = *mut _cl_mem;
pub type cl_program = *mut _cl_program;
pub type cl_kernel = *mut _cl_kernel;
pub type cl_event = *mut _cl_event;
pub type cl_sampler = *mut _cl_sampler;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct cl_image_format {
    pub image_channel_order: cl_uint,
    pub image_channel_data_type: cl_uint,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct cl_image_desc {
    pub image_type: cl_uint,
    pub image_width: usize,
    pub image_height: usize,
    pub image_depth: usize,
    pub image_array_size: usize,
    pub image_row_pitch: usize,
    pub image_slice_pitch: usize,
    pub num_mip_levels: cl_uint,
    pub num_samples: cl_uint,
    pub buffer: cl_mem,
}

pub type clIcdGetPlatformIDsKHR_fn = unsafe extern "system" fn(
    num_entries: cl_uint,
    platforms: *mut cl_platform_id,
    num_platforms: *mut cl_uint,
) -> cl_int;
pub type clIcdGetFunctionAddressForPlatformKHR_fn = unsafe extern "system" fn(
    platform: cl_platform_id,
    func_name: *const c_char,
) -> *mut c_void;
pub type clIcdSetPlatformDispatchDataKHR_fn =
    unsafe extern "system" fn(platform: cl_platform_id, disp_data: *mut c_void) -> cl_int;

pub type clGetLayerInfo_fn = unsafe extern "system" fn(
    param_name: cl_layer_info,
    param_value_size: usize,
    param_value: *mut c_void,
    param_value_size_ret: *mut usize,
) -> cl_int;
pub type clInitLayer_fn = unsafe extern "system" fn(
    num_entries: cl_uint,
    target_dispatch: *const _cl_icd_dispatch,
    num_entries_ret: *mut cl_uint,
    layer_dispatch: *mut *const _cl_icd_dispatch,
) -> cl_int;
pub type clInitLayerWithProperties_fn = unsafe extern "system" fn(
    num_entries: cl_uint,
    target_dispatch: *const _cl_icd_dispatch,
    num_entries_ret: *mut cl_uint,
    layer_dispatch: *mut *const _cl_icd_dispatch,
    properties: *const cl_layer_properties,
) -> cl_int;
pub type clDeinitLayer_fn = unsafe extern "system" fn() -> cl_int;

include!(concat!(env!("OUT_DIR"), "/generated.rs"));

#[repr(C)]
pub struct layer_icd {
    pub dl_handle: *mut c_void,
    pub dispatch: _cl_icd_dispatch,
    pub next_layer: *mut layer_icd,
    pub library_name: *mut c_char,
    pub layer_info_fn_ptr: Option<clGetLayerInfo_fn>,
    pub layer_deinit_fn_ptr: Option<clDeinitLayer_fn>,
}

#[derive(Copy, Clone)]
#[repr(C)]
pub struct vendor_icd {
    pub num_platforms: cl_uint,
    pub dl_handle: *mut c_void,
    pub ext_fn_ptr: Option<clGetExtensionFunctionAddress_fn>,
}

#[derive(Copy, Clone)]
#[repr(C)]
pub struct platform_icd {
    pub extension_suffix: *mut c_char,
    pub vicd_index: usize,
    pub pid: cl_platform_id,
    pub ngpus: cl_uint,
    pub ncpus: cl_uint,
    pub ndevs: cl_uint,
    pub disp_data: *mut _cl_disp_data,
    pub unloadable: cl_bool,
}

pub static mut _icds: Vec<vendor_icd> = Vec::new();
pub static mut _picds: Vec<platform_icd> = Vec::new();
pub static mut _num_icds: cl_uint = 0;
pub static mut _num_picds: cl_uint = 0;
pub static mut _first_layer: *mut layer_icd = null_mut();

pub static mut debug_ocl_icd_mask: c_int = 0;
static mut DEBUG_DONE: bool = false;
static mut ASSUME_ICD_EXTENSION: c_int = -1;

static INIT_ONCE: Once = Once::new();
static IN_INIT: AtomicBool = AtomicBool::new(false);
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static DEINITIALIZED: AtomicBool = AtomicBool::new(false);
static FORCE_LEGACY_TERMINATION: AtomicBool = AtomicBool::new(false);
static DISABLE_LIBRARY_UNLOADING: AtomicBool = AtomicBool::new(false);

static mut DEFAULT_PLATFORM_ID: cl_platform_id = null_mut();
static mut DEFAULT_SET: bool = false;

const ASSUME_ICD_EXTENSION_UNKNOWN: c_int = -1;
const ASSUME_ICD_EXTENSION_NO: c_int = 0;
const ASSUME_ICD_EXTENSION_YES: c_int = 1;
const ASSUME_ICD_EXTENSION_YES_AND_QUIET: c_int = 2;

#[inline]
pub fn debug_enabled(mask: c_int) -> bool {
    DEBUG_ENABLED && (mask == 0 || unsafe { (debug_ocl_icd_mask & mask) != 0 })
}

#[macro_export]
macro_rules! debug {
    ($mask:expr, $($arg:tt)*) => {{
        if $crate::debug_enabled($mask) {
            eprintln!("ocl-icd: {}", format_args!($($arg)*));
        }
    }};
}

pub fn debug_trace() {
    if debug_enabled(4) {
        eprintln!("ocl-icd: Entering");
    }
}

unsafe fn getenv_bytes(name: &[u8]) -> Option<Vec<u8>> {
    let ptr = libc::getenv(name.as_ptr() as *const c_char);
    if ptr.is_null() {
        None
    } else {
        Some(CStr::from_ptr(ptr).to_bytes().to_vec())
    }
}

fn check_true(value: &[u8]) -> bool {
    matches!(value, b"1" | b"T" | b"True" | b"true")
}

unsafe fn with_cpath<T>(path: &[u8], f: impl FnOnce(*const c_char) -> T) -> T {
    let len = path.iter().position(|&b| b == 0).unwrap_or(path.len());
    let mut buf = Vec::with_capacity(len + 1);
    buf.extend_from_slice(&path[..len]);
    buf.push(0);
    f(buf.as_ptr() as *const c_char)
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

unsafe fn read_first_line(path: &[u8]) -> Option<Vec<u8>> {
    with_cpath(path, |cpath| {
        let file = libc::fopen(cpath, b"rb\0".as_ptr() as *const c_char);
        if file.is_null() {
            return None;
        }
        if libc::fseek(file, 0, libc::SEEK_END) != 0 {
            libc::fclose(file);
            return None;
        }
        let length = libc::ftell(file);
        if length <= 0 {
            libc::fclose(file);
            return None;
        }
        libc::fseek(file, 0, libc::SEEK_SET);
        let mut buf = vec![0u8; length as usize + 1];
        let read = libc::fread(buf.as_mut_ptr() as *mut c_void, 1, length as usize, file);
        libc::fclose(file);
        if read == 0 {
            return None;
        }
        buf.truncate(read);
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            buf.truncate(pos);
        }
        if let Some(pos) = buf.iter().position(|&b| b == 0) {
            buf.truncate(pos);
        }
        Some(buf)
    })
}

unsafe fn read_dir_names(path: &[u8]) -> Option<Vec<Vec<u8>>> {
    with_cpath(path, |cpath| {
        let dir = libc::opendir(cpath);
        if dir.is_null() {
            return None;
        }
        let mut names = Vec::new();
        loop {
            let ent = libc::readdir(dir);
            if ent.is_null() {
                break;
            }
            let name = CStr::from_ptr((*ent).d_name.as_ptr()).to_bytes().to_vec();
            names.push(name);
        }
        libc::closedir(dir);
        Some(names)
    })
}

unsafe fn stat_path(path: &[u8]) -> (bool, bool) {
    with_cpath(path, |cpath| {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::stat(cpath, &mut st) == 0 {
            // mode_t is u32 on Linux but u16 on macOS, so keep the
            // platform's native type instead of casting to a fixed width.
            let mode: libc::mode_t = st.st_mode;
            let is_dir = (mode & libc::S_IFMT) == libc::S_IFDIR;
            (true, is_dir)
        } else {
            (false, false)
        }
    })
}

pub unsafe fn fn_from_addr<T: Copy>(addr: *mut c_void) -> Option<T> {
    if addr.is_null() {
        None
    } else {
        Some(transmute_copy::<*mut c_void, T>(&addr))
    }
}

pub unsafe fn dlsym_typed<T: Copy>(handle: *mut c_void, name: &[u8]) -> Option<T> {
    let addr = libc::dlsym(handle, name.as_ptr() as *const c_char);
    fn_from_addr::<T>(addr)
}

pub unsafe fn khr_icd2_has_tag(pid: cl_platform_id) -> bool {
    if pid.is_null() || (*pid).dispatch.is_null() {
        return false;
    }
    let dispatch = (*pid).dispatch;
    (*dispatch)
        .clGetPlatformIDs
        .map_or(0, |f| f as usize)
        == CL_ICD2_TAG_KHR
}

unsafe fn khr_icd2_has_unload_compiler_tag(pid: cl_platform_id) -> bool {
    if pid.is_null() || (*pid).dispatch.is_null() {
        return false;
    }
    let dispatch = (*pid).dispatch;
    (*dispatch).clUnloadCompiler.map_or(0, |f| f as usize) == CL_ICD2_TAG_KHR
}

pub unsafe fn khr_icd2_dispatch(object: *mut c_void) -> *mut _cl_icd_dispatch {
    let dispatch = *(object as *mut *mut _cl_icd_dispatch);
    if (*dispatch).clGetPlatformIDs.map_or(0, |f| f as usize) == CL_ICD2_TAG_KHR {
        let disp_data = *((object as *mut *mut c_void).add(1)) as *mut _cl_disp_data;
        &mut (*disp_data).dispatch
    } else {
        dispatch
    }
}

pub unsafe fn selectPlatformID(pid: cl_platform_id) -> cl_platform_id {
    if !pid.is_null() {
        pid
    } else {
        getDefaultPlatformID()
    }
}

pub unsafe fn getDefaultPlatformID() -> cl_platform_id {
    if !DEFAULT_SET {
        loop {
            if _num_picds == 0 {
                break;
            }
            let env = getenv_bytes(b"OCL_ICD_DEFAULT_PLATFORM\0");
            let mut num: c_long = 0;
            if let Some(value) = env {
                if value.is_empty() {
                    break;
                }
                let cvalue = CString::new(value).unwrap();
                let mut end: *mut c_char = null_mut();
                num = libc::strtol(cvalue.as_ptr(), &mut end, 10);
                if end == cvalue.as_ptr() as *mut c_char || *end != 0 {
                    break;
                }
            }
            if num < 0 || num >= _num_picds as c_long {
                break;
            }
            DEFAULT_PLATFORM_ID = _picds[num as usize].pid;
            break;
        }
        DEFAULT_SET = true;
    }
    DEFAULT_PLATFORM_ID
}

unsafe fn check_platform(pid: cl_platform_id) -> bool {
    (0.._num_picds as usize).any(|j| _picds[j].pid == pid)
}

unsafe fn set_err(errcode_ret: *mut cl_int, code: cl_int) {
    if !errcode_ret.is_null() {
        *errcode_ret = code;
    }
}

unsafe extern "system" fn clGetICDLoaderInfoOCLICD(
    param_name: cl_icdl_info,
    param_value_size: usize,
    param_value: *mut c_void,
    param_value_size_ret: *mut usize,
) -> cl_int {
    let string: &[u8] = match param_name {
        1 => OCL_ICD_OPENCL_VERSION_STRING,
        2 => PACKAGE_VERSION,
        3 => PACKAGE_NAME,
        4 => b"OCL Icd free software\0",
        _ => return CL_INVALID_VALUE,
    };
    if !param_value.is_null() {
        if string.len() > param_value_size {
            return CL_INVALID_VALUE;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(
                string.as_ptr(),
                param_value as *mut u8,
                string.len(),
            );
        }
    }
    if !param_value_size_ret.is_null() {
        unsafe { *param_value_size_ret = string.len() };
    }
    CL_SUCCESS
}

unsafe fn lookup_extension_function(func_name: *const c_char) -> Option<*mut c_void> {
    if func_name.is_null() {
        return None;
    }
    let name = CStr::from_ptr(func_name).to_bytes();
    if name.len() > 3 && (name.ends_with(b"KHR") || name.ends_with(b"EXT")) {
        for desc in function_description.iter() {
            if desc.name.is_null() {
                break;
            }
            if CStr::from_ptr(desc.name).to_bytes() == name {
                return Some(desc.addr);
            }
        }
    }
    None
}

pub unsafe fn clGetExtensionFunctionAddress_body(func_name: *const c_char) -> *mut c_void {
    if func_name.is_null() {
        return null_mut();
    }
    let name = CStr::from_ptr(func_name).to_bytes();
    if let Some(addr) = lookup_extension_function(func_name) {
        return addr;
    }
    for i in 0.._num_picds as usize {
        let suffix_ptr = _picds[i].extension_suffix;
        if suffix_ptr.is_null() {
            continue;
        }
        let suffix = CStr::from_ptr(suffix_ptr).to_bytes();
        if suffix.len() > name.len() {
            continue;
        }
        if name[name.len() - suffix.len()..] == *suffix {
            if let Some(ext) = _icds[_picds[i].vicd_index].ext_fn_ptr {
                return ext(func_name);
            }
            return null_mut();
        }
    }
    if name == b"clGetICDLoaderInfoOCLICD" {
        return clGetICDLoaderInfoOCLICD as *mut c_void;
    }
    null_mut()
}

pub unsafe fn clGetPlatformIDs_body(
    num_entries: cl_uint,
    platforms: *mut cl_platform_id,
    num_platforms: *mut cl_uint,
) -> cl_int {
    if platforms.is_null() && num_platforms.is_null() {
        return CL_INVALID_VALUE;
    }
    if num_entries == 0 && !platforms.is_null() {
        return CL_INVALID_VALUE;
    }
    if _num_icds == 0 || _num_picds == 0 {
        if !num_platforms.is_null() {
            *num_platforms = 0;
        }
        return CL_PLATFORM_NOT_FOUND_KHR;
    }
    if !num_platforms.is_null() {
        *num_platforms = _num_picds;
    }
    if !platforms.is_null() {
        let n = (_num_picds as usize).min(num_entries as usize);
        for i in 0..n {
            *platforms.add(i) = _picds[i].pid;
        }
    }
    CL_SUCCESS
}

pub unsafe fn clCreateContext_body(
    properties: *const isize,
    num_devices: cl_uint,
    devices: *const cl_device_id,
    pfn_notify: Option<
        unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void),
    >,
    user_data: *mut c_void,
    errcode_ret: *mut cl_int,
) -> cl_context {
    let mut i = 0usize;
    if !properties.is_null() {
        while *properties.add(i) != 0 {
            if *properties.add(i) == CL_CONTEXT_PLATFORM {
                let platform = *properties.add(i + 1) as cl_platform_id;
                if platform.is_null() {
                    set_err(errcode_ret, CL_INVALID_PLATFORM);
                    return null_mut();
                }
                if !check_platform(platform) {
                    set_err(errcode_ret, CL_INVALID_PLATFORM);
                    return null_mut();
                }
                let dispatch = khr_icd2_dispatch(platform as *mut c_void);
                return ((*dispatch).clCreateContext.unwrap())(
                    properties,
                    num_devices,
                    devices,
                    pfn_notify,
                    user_data,
                    errcode_ret,
                );
            }
            i += 2;
        }
    }
    if devices.is_null() || num_devices == 0 {
        set_err(errcode_ret, CL_INVALID_VALUE);
        return null_mut();
    }
    if (*devices).is_null() {
        set_err(errcode_ret, CL_INVALID_DEVICE);
        return null_mut();
    }
    let dispatch = khr_icd2_dispatch(*devices as *mut c_void);
    ((*dispatch).clCreateContext.unwrap())(
        properties,
        num_devices,
        devices,
        pfn_notify,
        user_data,
        errcode_ret,
    )
}

pub unsafe fn clCreateContextFromType_body(
    properties: *const isize,
    device_type: cl_device_type,
    pfn_notify: Option<
        unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void),
    >,
    user_data: *mut c_void,
    errcode_ret: *mut cl_int,
) -> cl_context {
    if _num_picds == 0 {
        set_err(errcode_ret, CL_INVALID_PLATFORM);
        return null_mut();
    }
    let mut i = 0usize;
    if !properties.is_null() {
        while *properties.add(i) != 0 {
            if *properties.add(i) == CL_CONTEXT_PLATFORM {
                let platform = *properties.add(i + 1) as cl_platform_id;
                if platform.is_null() {
                    set_err(errcode_ret, CL_INVALID_PLATFORM);
                    return null_mut();
                }
                if !check_platform(platform) {
                    set_err(errcode_ret, CL_INVALID_PLATFORM);
                    return null_mut();
                }
                let dispatch = khr_icd2_dispatch(platform as *mut c_void);
                return ((*dispatch).clCreateContextFromType.unwrap())(
                    properties,
                    device_type,
                    pfn_notify,
                    user_data,
                    errcode_ret,
                );
            }
            i += 2;
        }
    } else {
        let default_platform = getDefaultPlatformID();
        if default_platform.is_null() {
            set_err(errcode_ret, CL_INVALID_PLATFORM);
            return null_mut();
        }
        let dispatch = khr_icd2_dispatch(default_platform as *mut c_void);
        return ((*dispatch).clCreateContextFromType.unwrap())(
            properties,
            device_type,
            pfn_notify,
            user_data,
            errcode_ret,
        );
    }
    set_err(errcode_ret, CL_INVALID_PLATFORM);
    null_mut()
}

pub unsafe fn clGetGLContextInfoKHR_body(
    properties: *const isize,
    param_name: cl_uint,
    param_value_size: usize,
    param_value: *mut c_void,
    param_value_size_ret: *mut usize,
) -> cl_int {
    let mut i = 0usize;
    if !properties.is_null() {
        while *properties.add(i) != 0 {
            if *properties.add(i) == CL_CONTEXT_PLATFORM {
                let platform = *properties.add(i + 1) as cl_platform_id;
                if platform.is_null() || !check_platform(platform) {
                    return CL_INVALID_PLATFORM;
                }
                let dispatch = khr_icd2_dispatch(platform as *mut c_void);
                return ((*dispatch).clGetGLContextInfoKHR.unwrap())(
                    properties,
                    param_name,
                    param_value_size,
                    param_value,
                    param_value_size_ret,
                );
            }
            i += 2;
        }
    }
    CL_INVALID_PLATFORM
}

pub unsafe fn clWaitForEvents_body(
    num_events: cl_uint,
    event_list: *const cl_event,
) -> cl_int {
    if num_events == 0 || event_list.is_null() {
        return CL_INVALID_VALUE;
    }
    if (*event_list).is_null() {
        return CL_INVALID_EVENT;
    }
    let dispatch = khr_icd2_dispatch(*event_list as *mut c_void);
    ((*dispatch).clWaitForEvents.unwrap())(num_events, event_list)
}

pub unsafe fn clUnloadCompiler_body() -> cl_int {
    CL_SUCCESS
}

// ---------------------------------------------------------------------------
// Specific dispatch entry points (used by master_dispatch).
// ---------------------------------------------------------------------------

pub unsafe extern "system" fn clGetExtensionFunctionAddress_disp(
    func_name: *const c_char,
) -> *mut c_void {
    clGetExtensionFunctionAddress_body(func_name)
}

pub unsafe extern "system" fn clGetPlatformIDs_disp(
    num_entries: cl_uint,
    platforms: *mut cl_platform_id,
    num_platforms: *mut cl_uint,
) -> cl_int {
    clGetPlatformIDs_body(num_entries, platforms, num_platforms)
}

pub unsafe extern "system" fn clCreateContext_disp(
    properties: *const isize,
    num_devices: cl_uint,
    devices: *const cl_device_id,
    pfn_notify: Option<
        unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void),
    >,
    user_data: *mut c_void,
    errcode_ret: *mut cl_int,
) -> cl_context {
    clCreateContext_body(
        properties,
        num_devices,
        devices,
        pfn_notify,
        user_data,
        errcode_ret,
    )
}

pub unsafe extern "system" fn clCreateContextFromType_disp(
    properties: *const isize,
    device_type: cl_device_type,
    pfn_notify: Option<
        unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void),
    >,
    user_data: *mut c_void,
    errcode_ret: *mut cl_int,
) -> cl_context {
    clCreateContextFromType_body(
        properties,
        device_type,
        pfn_notify,
        user_data,
        errcode_ret,
    )
}

pub unsafe extern "system" fn clGetGLContextInfoKHR_disp(
    properties: *const isize,
    param_name: cl_uint,
    param_value_size: usize,
    param_value: *mut c_void,
    param_value_size_ret: *mut usize,
) -> cl_int {
    clGetGLContextInfoKHR_body(
        properties,
        param_name,
        param_value_size,
        param_value,
        param_value_size_ret,
    )
}

pub unsafe extern "system" fn clWaitForEvents_disp(
    num_events: cl_uint,
    event_list: *const cl_event,
) -> cl_int {
    clWaitForEvents_body(num_events, event_list)
}

pub unsafe extern "system" fn clUnloadCompiler_disp() -> cl_int {
    clUnloadCompiler_body()
}

// ---------------------------------------------------------------------------
// Exported OpenCL entry points implemented directly by the loader.
// ---------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "system" fn clGetExtensionFunctionAddress(
    func_name: *const c_char,
) -> *mut c_void {
    debug_trace();
    _initClIcd_no_inline();
    if !_first_layer.is_null() {
        return ((*_first_layer).dispatch.clGetExtensionFunctionAddress.unwrap())(func_name);
    }
    clGetExtensionFunctionAddress_body(func_name)
}

#[no_mangle]
pub unsafe extern "system" fn clGetPlatformIDs(
    num_entries: cl_uint,
    platforms: *mut cl_platform_id,
    num_platforms: *mut cl_uint,
) -> cl_int {
    debug_trace();
    _initClIcd_no_inline();
    if !_first_layer.is_null() {
        return ((*_first_layer).dispatch.clGetPlatformIDs.unwrap())(
            num_entries,
            platforms,
            num_platforms,
        );
    }
    clGetPlatformIDs_body(num_entries, platforms, num_platforms)
}

#[no_mangle]
pub unsafe extern "system" fn clCreateContext(
    properties: *const isize,
    num_devices: cl_uint,
    devices: *const cl_device_id,
    pfn_notify: Option<
        unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void),
    >,
    user_data: *mut c_void,
    errcode_ret: *mut cl_int,
) -> cl_context {
    debug_trace();
    _initClIcd_no_inline();
    if !_first_layer.is_null() {
        return ((*_first_layer).dispatch.clCreateContext.unwrap())(
            properties,
            num_devices,
            devices,
            pfn_notify,
            user_data,
            errcode_ret,
        );
    }
    clCreateContext_body(
        properties,
        num_devices,
        devices,
        pfn_notify,
        user_data,
        errcode_ret,
    )
}

#[no_mangle]
pub unsafe extern "system" fn clCreateContextFromType(
    properties: *const isize,
    device_type: cl_device_type,
    pfn_notify: Option<
        unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void),
    >,
    user_data: *mut c_void,
    errcode_ret: *mut cl_int,
) -> cl_context {
    debug_trace();
    _initClIcd_no_inline();
    if !_first_layer.is_null() {
        return ((*_first_layer).dispatch.clCreateContextFromType.unwrap())(
            properties,
            device_type,
            pfn_notify,
            user_data,
            errcode_ret,
        );
    }
    clCreateContextFromType_body(
        properties,
        device_type,
        pfn_notify,
        user_data,
        errcode_ret,
    )
}

#[no_mangle]
pub unsafe extern "system" fn clGetGLContextInfoKHR(
    properties: *const isize,
    param_name: cl_uint,
    param_value_size: usize,
    param_value: *mut c_void,
    param_value_size_ret: *mut usize,
) -> cl_int {
    debug_trace();
    _initClIcd_no_inline();
    if !_first_layer.is_null() {
        return ((*_first_layer).dispatch.clGetGLContextInfoKHR.unwrap())(
            properties,
            param_name,
            param_value_size,
            param_value,
            param_value_size_ret,
        );
    }
    clGetGLContextInfoKHR_body(
        properties,
        param_name,
        param_value_size,
        param_value,
        param_value_size_ret,
    )
}

#[no_mangle]
pub unsafe extern "system" fn clWaitForEvents(
    num_events: cl_uint,
    event_list: *const cl_event,
) -> cl_int {
    debug_trace();
    if !_first_layer.is_null() {
        return ((*_first_layer).dispatch.clWaitForEvents.unwrap())(num_events, event_list);
    }
    clWaitForEvents_body(num_events, event_list)
}

#[no_mangle]
pub unsafe extern "system" fn clUnloadCompiler() -> cl_int {
    debug_trace();
    if !_first_layer.is_null() {
        return ((*_first_layer).dispatch.clUnloadCompiler.unwrap())();
    }
    clUnloadCompiler_body()
}

// ---------------------------------------------------------------------------
// Discovery and initialization.
// ---------------------------------------------------------------------------

unsafe fn assume_icd_extension() -> c_int {
    if ASSUME_ICD_EXTENSION == ASSUME_ICD_EXTENSION_UNKNOWN {
        ASSUME_ICD_EXTENSION = match getenv_bytes(b"OCL_ICD_ASSUME_ICD_EXTENSION\0") {
            None => ASSUME_ICD_EXTENSION_NO,
            Some(value) if value.is_empty() => ASSUME_ICD_EXTENSION_NO,
            Some(value) if value == b"debug" => ASSUME_ICD_EXTENSION_YES,
            Some(_) => ASSUME_ICD_EXTENSION_YES_AND_QUIET,
        };
    }
    ASSUME_ICD_EXTENSION
}

unsafe fn get_function_addr(
    dlh: *mut c_void,
    ext_fn: Option<clGetExtensionFunctionAddress_fn>,
    name: &[u8],
) -> *mut c_void {
    debug!(2, "Looking for function {}", String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]));
    let addr1 = libc::dlsym(dlh, name.as_ptr() as *const c_char);
    if addr1.is_null() {
        debug!(1, "Missing global symbol '{}' in ICD, should be skipped", String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]));
    }
    let mut addr2: *mut c_void = null_mut();
    if let Some(ext) = ext_fn {
        addr2 = ext(name.as_ptr() as *const c_char);
        if addr2.is_null() {
            debug!(1, "Missing function '{}' in ICD, should be skipped", String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]));
        }
    }
    if addr2.is_null() {
        addr1
    } else {
        addr2
    }
}

unsafe fn load_icd(path: &[u8]) -> bool {
    debug!(2, "Loading ICD '{}'", String::from_utf8_lossy(path));
    let handle = with_cpath(path, |cpath| {
        libc::dlopen(cpath, libc::RTLD_LAZY | libc::RTLD_LOCAL)
    });
    if handle.is_null() {
        let err = libc::dlerror();
        if !err.is_null() {
            debug!(1, "error while dlopening the IDL: '{}' => skipping ICD", CStr::from_ptr(err).to_string_lossy());
        } else {
            debug!(1, "error while dlopening the IDL: unknown error => skipping ICD");
        }
        false
    } else {
        debug!(2, "ICD[{}] loaded", _icds.len());
        _icds.push(vendor_icd {
            num_platforms: 0,
            dl_handle: handle,
            ext_fn_ptr: None,
        });
        true
    }
}

unsafe fn open_driver(dir_path: Option<&[u8]>, file_path: &[u8]) -> bool {
    let mut path = Vec::new();
    if let Some(dir) = dir_path {
        path.extend_from_slice(dir);
        path.push(b'/');
    }
    path.extend_from_slice(file_path);
    debug!(2, "Considering file '{}'", String::from_utf8_lossy(&path));
    match read_first_line(&path) {
        Some(line) => load_icd(&line),
        None => false,
    }
}

unsafe fn malloc_clGetPlatformInfo(
    plt_info: clGetPlatformInfo_fn,
    pid: cl_platform_id,
    cname: cl_platform_info,
    sname: &str,
) -> *mut c_char {
    let mut size: usize = 0;
    let error = plt_info(pid, cname, 0, null_mut(), &mut size);
    if error != CL_SUCCESS {
        debug!(1, "Error {} while requesting {} in platform {:p}", error, sname, pid);
        return null_mut();
    }
    let value = libc::malloc(size.max(1)) as *mut c_char;
    if value.is_null() {
        debug!(1, "Error in malloc while requesting {} in platform {:p}", sname, pid);
        return null_mut();
    }
    let error = plt_info(pid, cname, size, value as *mut c_void, null_mut());
    if error != CL_SUCCESS {
        libc::free(value as *mut c_void);
        debug!(1, "Error {} while requesting {} in platform {:p}", error, sname, pid);
        return null_mut();
    }
    value
}

unsafe fn count_devices(p: &mut platform_icd) {
    p.ngpus = 0;
    p.ncpus = 0;
    p.ndevs = 0;
    let dispatch = khr_icd2_dispatch(p.pid as *mut c_void);
    let get_device_ids = (*dispatch).clGetDeviceIDs.unwrap();
    let mut error = get_device_ids(p.pid, CL_DEVICE_TYPE_GPU, 0, null_mut(), &mut p.ngpus);
    if error != CL_SUCCESS && error != CL_DEVICE_NOT_FOUND {
        debug!(1, "Error {} while counting GPU devices in platform {:p}", error, p.pid);
    }
    error = get_device_ids(p.pid, CL_DEVICE_TYPE_CPU, 0, null_mut(), &mut p.ncpus);
    if error != CL_SUCCESS && error != CL_DEVICE_NOT_FOUND {
        debug!(1, "Error {} while counting CPU devices in platform {:p}", error, p.pid);
    }
    error = get_device_ids(p.pid, CL_DEVICE_TYPE_ALL, 0, null_mut(), &mut p.ndevs);
    if error != CL_SUCCESS && error != CL_DEVICE_NOT_FOUND {
        debug!(1, "Error {} while counting ALL devices in platform {:p}", error, p.pid);
    }
}

unsafe fn sort_platforms() {
    let npicds = _num_picds as usize;
    debug!(1, "Nb platefroms: {}", npicds);
    if npicds <= 1 {
        return;
    }
    let sort = getenv_bytes(b"OCL_ICD_PLATFORM_SORT\0");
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
    for p in _picds.iter_mut() {
        count_devices(p);
    }
    _picds.sort_by(|a, b| {
        b.ngpus
            .cmp(&a.ngpus)
            .then(b.ncpus.cmp(&a.ncpus))
            .then(b.ndevs.cmp(&a.ndevs))
    });
}

unsafe fn find_and_check_platforms(num_icds: usize) {
    _num_icds = 0;
    for i in 0..num_icds {
        debug!(2, "Checking ICD {}/{}", i, num_icds);
        let current = _icds[i];
        let dlh = current.dl_handle;
        let ext_fn = fn_from_addr::<clGetExtensionFunctionAddress_fn>(get_function_addr(
            dlh,
            None,
            b"clGetExtensionFunctionAddress\0",
        ));
        let plt_fn = fn_from_addr::<clIcdGetPlatformIDsKHR_fn>(get_function_addr(
            dlh,
            ext_fn,
            b"clIcdGetPlatformIDsKHR\0",
        ));
        if ext_fn.is_none() || plt_fn.is_none() {
            debug!(1, "Missing symbols in ICD, skipping it");
            continue;
        }
        let mut plt_info = fn_from_addr::<clGetPlatformInfo_fn>(get_function_addr(
            dlh,
            ext_fn,
            b"clGetPlatformInfo\0",
        ));
        if plt_info.is_none() {
            match assume_icd_extension() {
                ASSUME_ICD_EXTENSION_NO => {
                    debug!(1, "Missing 'clGetPlatformInfo' symbol in ICD, skipping it (use OCL_ICD_ASSUME_ICD_EXTENSION to ignore this check)");
                    continue;
                }
                ASSUME_ICD_EXTENSION_YES => {
                    debug!(2, "Missing 'clGetPlatformInfo' symbol in ICD, but still continuing due to OCL_ICD_ASSUME_ICD_EXTENSION");
                }
                _ => {}
            }
        }
        let mut num_platforms: cl_uint = 0;
        let error = plt_fn.unwrap()(0, null_mut(), &mut num_platforms);
        if error != CL_SUCCESS || num_platforms == 0 {
            debug!(2, "No platform in ICD, skipping it");
            continue;
        }
        let mut platforms = vec![null_mut(); num_platforms as usize];
        let error = plt_fn.unwrap()(num_platforms, platforms.as_mut_ptr(), null_mut());
        if error != CL_SUCCESS {
            debug!(1, "Error in loading ICD platforms, skipping ICD");
            continue;
        }
        _picds.reserve(num_platforms as usize);
        let pltfn_fn = fn_from_addr::<clIcdGetFunctionAddressForPlatformKHR_fn>(
            get_function_addr(dlh, ext_fn, b"clIcdGetFunctionAddressForPlatformKHR\0"),
        );
        let spltdd_fn = fn_from_addr::<clIcdSetPlatformDispatchDataKHR_fn>(
            get_function_addr(dlh, ext_fn, b"clIcdSetPlatformDispatchDataKHR\0"),
        );
        let mut num_valid_platforms: cl_uint = 0;
        for j in 0..num_platforms as usize {
            debug!(2, "Checking platform {}", j);
            let mut p = platform_icd {
                extension_suffix: null_mut(),
                vicd_index: _num_icds as usize,
                pid: platforms[j],
                ngpus: 0,
                ncpus: 0,
                ndevs: 0,
                disp_data: null_mut(),
                unloadable: 0,
            };
            if khr_icd2_has_tag(p.pid) {
                if pltfn_fn.is_none() {
                    debug!(1, "Found icd 2 platform, but it is missing clIcdGetFunctionAddressForPlatformKHR, skipping it");
                    continue;
                }
                if spltdd_fn.is_none() {
                    debug!(1, "Found icd 2 platform, but it is missing clIcdSetPlatformDispatchDataKHR, skipping it");
                    continue;
                }
                if !khr_icd2_has_unload_compiler_tag(p.pid) {
                    debug!(1, "Found icd 2 platform, but it is missing clUnloadCompiler tag, skipping it");
                    continue;
                }
                let mut data = Box::new(_cl_disp_data {
                    dispatch: std::mem::zeroed(),
                });
                _populate_dispatch_table(p.pid, pltfn_fn.unwrap(), &mut data.dispatch);
                spltdd_fn.unwrap()(p.pid, &mut *data as *mut _cl_disp_data as *mut c_void);
                p.disp_data = Box::into_raw(data);
                debug!(2, "Found icd 2 platform, using loader managed dispatch");
            }
            if plt_info.is_none() {
                let dispatch = khr_icd2_dispatch(p.pid as *mut c_void);
                plt_info = (*dispatch).clGetPlatformInfo;
                if plt_info.is_none() {
                    debug!(1, "Missing clGetPlatformInfo even in ICD dispatch table, skipping it");
                    continue;
                }
            }
            match assume_icd_extension() {
                ASSUME_ICD_EXTENSION_NO => {
                    let param = malloc_clGetPlatformInfo(
                        plt_info.unwrap(),
                        p.pid,
                        CL_PLATFORM_EXTENSIONS,
                        "extensions",
                    );
                    if param.is_null() {
                        debug!(1, "Skipping platform {}", j);
                        continue;
                    }
                    let extensions = CStr::from_ptr(param).to_bytes();
                    let has_icd = find_subslice(extensions, b"cl_khr_icd");
                    let has_unloadable = find_subslice(extensions, b"cl_khr_icd_unloadable");
                    libc::free(param as *mut c_void);
                    if !has_icd {
                        debug!(1, "Missing khr extension in platform {}, skipping it", j);
                        continue;
                    }
                    if has_unloadable {
                        plt_info.unwrap()(
                            p.pid,
                            CL_PLATFORM_UNLOADABLE_KHR,
                            size_of::<cl_bool>(),
                            &mut p.unloadable as *mut cl_bool as *mut c_void,
                            null_mut(),
                        );
                    }
                }
                ASSUME_ICD_EXTENSION_YES => {
                    debug!(2, "Assuming cl_khr_icd extension without checking for it");
                }
                _ => {}
            }
            let suffix = malloc_clGetPlatformInfo(
                plt_info.unwrap(),
                p.pid,
                CL_PLATFORM_ICD_SUFFIX_KHR,
                "suffix",
            );
            if suffix.is_null() {
                debug!(1, "Skipping platform {}", j);
                continue;
            }
            p.extension_suffix = suffix;
            debug!(8, "Extension suffix: {}", CStr::from_ptr(suffix).to_string_lossy());
            _picds.push(p);
            num_valid_platforms += 1;
            _num_picds += 1;
        }
        if num_valid_platforms != 0 {
            _icds[_num_icds as usize] = vendor_icd {
                num_platforms: num_valid_platforms,
                dl_handle: dlh,
                ext_fn_ptr: ext_fn,
            };
            _num_icds += 1;
        } else {
            libc::dlclose(dlh);
        }
    }
    sort_platforms();
}

unsafe fn init_layer(layer_path: &[u8]) {
    if layer_path.is_empty() {
        return;
    }
    debug!(2, "Considering file '{}'", String::from_utf8_lossy(layer_path));
    let handle = with_cpath(layer_path, |cpath| {
        libc::dlopen(cpath, libc::RTLD_LAZY | libc::RTLD_LOCAL)
    });
    if handle.is_null() {
        debug!(1, "Layer: {} could not be loaded", String::from_utf8_lossy(layer_path));
        return;
    }
    let mut current = _first_layer;
    while !current.is_null() {
        if (*current).dl_handle == handle {
            debug!(1, "Layer: {} already loaded", String::from_utf8_lossy(layer_path));
            libc::dlclose(handle);
            return;
        }
        current = (*current).next_layer;
    }
    let layer_info = dlsym_typed::<clGetLayerInfo_fn>(handle, b"clGetLayerInfo\0");
    if layer_info.is_none() {
        libc::dlclose(handle);
        debug!(1, "Layer: {} was rejected", String::from_utf8_lossy(layer_path));
        return;
    }
    let mut init_layer_fn: Option<clInitLayer_fn> = None;
    let mut init_layer_with_properties_fn: Option<clInitLayerWithProperties_fn> = None;
    let mut deinit_layer_fn: Option<clDeinitLayer_fn> = None;
    if FORCE_LEGACY_TERMINATION.load(Ordering::Acquire) {
        init_layer_fn = dlsym_typed::<clInitLayer_fn>(handle, b"clInitLayer\0");
        if init_layer_fn.is_none() {
            libc::dlclose(handle);
            debug!(1, "Layer: {} was rejected", String::from_utf8_lossy(layer_path));
            return;
        }
    } else {
        init_layer_with_properties_fn =
            dlsym_typed::<clInitLayerWithProperties_fn>(handle, b"clInitLayerWithProperties\0");
        if init_layer_with_properties_fn.is_none() {
            libc::dlclose(handle);
            debug!(1, "Layer: {} was rejected", String::from_utf8_lossy(layer_path));
            return;
        }
        deinit_layer_fn = dlsym_typed::<clDeinitLayer_fn>(handle, b"clDeinitLayer\0");
    }
    let mut layer_version: cl_layer_api_version = 0;
    let err = layer_info.unwrap()(
        CL_LAYER_API_VERSION,
        size_of::<cl_layer_api_version>(),
        &mut layer_version as *mut cl_layer_api_version as *mut c_void,
        null_mut(),
    );
    if err != CL_SUCCESS {
        libc::dlclose(handle);
        debug!(1, "Layer: {} api version could not be queried", String::from_utf8_lossy(layer_path));
        return;
    }
    if layer_version != CL_LAYER_API_VERSION_100 {
        libc::dlclose(handle);
        debug!(1, "Layer: {} api version not supported", String::from_utf8_lossy(layer_path));
        return;
    }
    let target_dispatch: *const _cl_icd_dispatch = if !_first_layer.is_null() {
        &(*_first_layer).dispatch
    } else {
        &master_dispatch
    };
    let mut layer_dispatch: *const _cl_icd_dispatch = null();
    let mut layer_dispatch_num_entries: cl_uint = 0;
    let err = if FORCE_LEGACY_TERMINATION.load(Ordering::Acquire) {
        init_layer_fn.unwrap()(
            (OCL_ICD_LAST_FUNCTION + 1) as cl_uint,
            target_dispatch,
            &mut layer_dispatch_num_entries,
            &mut layer_dispatch,
        )
    } else {
        init_layer_with_properties_fn.unwrap()(
            (OCL_ICD_LAST_FUNCTION + 1) as cl_uint,
            target_dispatch,
            &mut layer_dispatch_num_entries,
            &mut layer_dispatch,
            null(),
        )
    };
    if err != CL_SUCCESS || layer_dispatch.is_null() || layer_dispatch_num_entries == 0 {
        libc::dlclose(handle);
        debug!(1, "Layer: {} could not be initialized", String::from_utf8_lossy(layer_path));
        return;
    }
    let mut new_layer = Box::new(layer_icd {
        dl_handle: handle,
        dispatch: std::mem::zeroed(),
        next_layer: null_mut(),
        library_name: null_mut(),
        layer_info_fn_ptr: layer_info,
        layer_deinit_fn_ptr: deinit_layer_fn,
    });
    let limit = (layer_dispatch_num_entries as usize).min(OCL_ICD_LAST_FUNCTION + 1);
    let src = layer_dispatch as *const usize;
    let target = target_dispatch as *const usize;
    let dst = &mut new_layer.dispatch as *mut _cl_icd_dispatch as *mut usize;
    for i in 0..limit {
        let entry = *src.add(i);
        *dst.add(i) = if entry != 0 { entry } else { *target.add(i) };
    }
    for i in limit..=OCL_ICD_LAST_FUNCTION {
        *dst.add(i) = *target.add(i);
    }
    let name_len = layer_path.iter().position(|&b| b == 0).unwrap_or(layer_path.len());
    let name = libc::malloc(name_len + 1) as *mut c_char;
    if !name.is_null() {
        std::ptr::copy_nonoverlapping(layer_path.as_ptr(), name as *mut u8, name_len);
        *name.add(name_len) = 0;
    }
    new_layer.library_name = name;
    new_layer.next_layer = _first_layer;
    _first_layer = Box::into_raw(new_layer);
}

unsafe fn init_system_layers() {
    let layer_path = match getenv_bytes(b"OPENCL_LAYER_PATH\0") {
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
    let (exists, is_dir) = stat_path(&layer_path);
    if !exists {
        debug!(1, "Cannot stat '{}'. Aborting", String::from_utf8_lossy(&layer_path));
        return;
    }
    if !is_dir {
        debug!(1, "'{}' is not a directory. Aborting", String::from_utf8_lossy(&layer_path));
        return;
    }
    let names = match read_dir_names(&layer_path) {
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
    paths.sort_by(|a, b| {
        let ca = CString::new(a.clone()).unwrap();
        let cb = CString::new(b.clone()).unwrap();
        libc::strcoll(ca.as_ptr(), cb.as_ptr()).cmp(&0)
    });
    for path in paths {
        if let Some(line) = read_first_line(&path) {
            init_layer(&line);
        }
    }
}

unsafe fn init_layers() {
    init_system_layers();
    if let Some(layers) = getenv_bytes(b"OPENCL_LAYERS\0") {
        let mut start = 0usize;
        for (i, &b) in layers.iter().enumerate() {
            if b == b':' {
                init_layer(&layers[start..i]);
                start = i + 1;
            }
        }
        init_layer(&layers[start..]);
    }
}

unsafe fn abort_init(close_handles: bool) {
    if close_handles {
        for icd in _icds.drain(..) {
            if !icd.dl_handle.is_null() {
                libc::dlclose(icd.dl_handle);
            }
        }
    } else {
        // Handles have already been dealt with by find_and_check_platforms.
        _icds = Vec::new();
    }
    _picds = Vec::new();
    _num_icds = 0;
    _num_picds = 0;
}

unsafe fn init_cl_icd() {
    debug_init_impl();
    let force_legacy = getenv_bytes(b"OCL_ICD_FORCE_LEGACY_TERMINATION\0")
        .map(|v| check_true(&v))
        .unwrap_or(false);
    let disable_unloading = getenv_bytes(b"OCL_ICD_DISABLE_DYNAMIC_LIBRARY_UNLOADING\0")
        .map(|v| check_true(&v))
        .unwrap_or(false);
    FORCE_LEGACY_TERMINATION.store(force_legacy, Ordering::Release);
    DISABLE_LIBRARY_UNLOADING.store(disable_unloading, Ordering::Release);

    _icds = Vec::new();
    _picds = Vec::new();
    _num_icds = 0;
    _num_picds = 0;

    let icd_filenames = getenv_bytes(b"OCL_ICD_FILENAMES\0");
    if let Some(ref names) = icd_filenames {
        debug!(8, "OCL_ICD_FILENAMES set to '{}', using it", String::from_utf8_lossy(names));
        if !names.is_empty() {
            for name in names.split(|&b| b == b':') {
                load_icd(name);
            }
        }
    }

    let vendor_path = match getenv_bytes(b"OPENCL_VENDOR_PATH\0") {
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
    let dir_path = match getenv_bytes(b"OCL_ICD_VENDORS\0") {
        Some(value) if !value.is_empty() => value,
        _ => {
            is_dir = true;
            vendor_path.clone()
        }
    };
    if !is_dir {
        let (_exists, dir) = stat_path(&dir_path);
        if dir {
            is_dir = true;
        }
    }
    if !is_dir {
        debug!(2, "Only loading '{}' as an ICD", String::from_utf8_lossy(&dir_path));
        if string_end_with(&dir_path, b".icd") {
            let before = _icds.len();
            if !dir_path.contains(&b'/') {
                open_driver(Some(&vendor_path), &dir_path);
            }
            if _icds.len() == before {
                open_driver(None, &dir_path);
            }
        } else {
            load_icd(&dir_path);
        }
    } else {
        debug!(2, "Reading icd list from '{}'", String::from_utf8_lossy(&dir_path));
        let names = match read_dir_names(&dir_path) {
            Some(names) => names,
            None => {
                debug!(1, "Cannot open '{}' as a directory", String::from_utf8_lossy(&dir_path));
                abort_init(true);
                return;
            }
        };
        for name in names {
            if string_end_with(&name, b".icd") {
                open_driver(Some(&dir_path), &name);
            }
        }
    }
    if _icds.is_empty() {
        abort_init(true);
        return;
    }
    find_and_check_platforms(_icds.len());
    if _num_icds == 0 {
        abort_init(false);
        return;
    }
    _icds.truncate(_num_icds as usize);
    debug!(1, "{} valid vendor(s)!", _num_icds);
    init_layers();
}

fn debug_init_impl() {
    unsafe {
        if DEBUG_DONE {
            return;
        }
        if let Some(value) = getenv_bytes(b"OCL_ICD_DEBUG\0") {
            let cvalue = CString::new(value).unwrap();
            debug_ocl_icd_mask = libc::atoi(cvalue.as_ptr());
            if *cvalue.as_ptr() == 0 {
                debug_ocl_icd_mask = 1;
            }
        }
        DEBUG_DONE = true;
    }
}

pub unsafe fn _initClIcd_no_inline() {
    if INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    if IN_INIT.load(Ordering::Acquire) {
        return;
    }
    INIT_ONCE.call_once(|| {
        IN_INIT.store(true, Ordering::Release);
        init_cl_icd();
        IN_INIT.store(false, Ordering::Release);
    });
    INITIALIZED.store(true, Ordering::Release);
}

// ---------------------------------------------------------------------------
// Deinitialization.
// ---------------------------------------------------------------------------

static mut DEINIT_LAYER: std::mem::MaybeUninit<layer_icd> = std::mem::MaybeUninit::uninit();

pub unsafe fn _deinitClIcd_no_inline() {
    if DEINITIALIZED.swap(true, Ordering::SeqCst) {
        return;
    }
    if FORCE_LEGACY_TERMINATION.load(Ordering::Acquire) {
        debug!(2, "Loader termination disabled");
        return;
    }
    debug!(2, "Terminating loader");
    let head_layer = _first_layer;
    let deinit_ptr = DEINIT_LAYER.as_mut_ptr();
    std::ptr::write(
        deinit_ptr,
        layer_icd {
            dl_handle: null_mut(),
            dispatch: deinit_dispatch,
            next_layer: null_mut(),
            library_name: null_mut(),
            layer_info_fn_ptr: None,
            layer_deinit_fn_ptr: None,
        },
    );
    _first_layer = deinit_ptr;

    debug!(2, "Unloading layers");
    let mut current = head_layer;
    while !current.is_null() {
        let next = (*current).next_layer;
        if !(*current).library_name.is_null() {
            libc::free((*current).library_name as *mut c_void);
        }
        if let Some(deinit) = (*current).layer_deinit_fn_ptr {
            let err = deinit();
            if err != CL_SUCCESS {
                debug!(1, "Layer deinit returned error");
            }
        }
        if !DISABLE_LIBRARY_UNLOADING.load(Ordering::Acquire) {
            libc::dlclose((*current).dl_handle);
        }
        drop(Box::from_raw(current));
        current = next;
    }

    debug!(2, "Unloading icds");
    for p in _picds.iter() {
        if !p.extension_suffix.is_null() {
            libc::free(p.extension_suffix as *mut c_void);
        }
        if !p.disp_data.is_null() {
            drop(Box::from_raw(p.disp_data));
        }
        if p.unloadable != 0 && p.vicd_index < _icds.len() {
            _icds[p.vicd_index].num_platforms =
                _icds[p.vicd_index].num_platforms.wrapping_sub(1);
        }
    }
    _picds = Vec::new();
    _num_picds = 0;
    // Unload in reverse order of loading.  Platform sorting only permutes
    // _picds and therefore cannot affect this order.
    for i in (0.._icds.len()).rev() {
        if _icds[i].num_platforms == 0 && !_icds[i].dl_handle.is_null() {
            if !DISABLE_LIBRARY_UNLOADING.load(Ordering::Acquire) {
                libc::dlclose(_icds[i].dl_handle);
            }
        }
    }
    _icds = Vec::new();
    _num_icds = 0;
}

// ---------------------------------------------------------------------------
// cllayerinfo support (used by the small C launcher).
// ---------------------------------------------------------------------------

unsafe fn silence_fd(fd: c_int) -> c_int {
    let backup = libc::dup(fd);
    let nullfd = libc::open(b"/dev/null\0".as_ptr() as *const c_char, libc::O_WRONLY);
    if nullfd >= 0 {
        libc::dup2(nullfd, fd);
        libc::close(nullfd);
    }
    backup
}

unsafe fn restore_fd(fd: c_int, backup: c_int) {
    if backup >= 0 {
        libc::dup2(backup, fd);
        libc::close(backup);
    }
}

#[no_mangle]
pub unsafe extern "C" fn ocl_icd_rust_cllayerinfo() -> c_int {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    let out_backup = silence_fd(1);
    let err_backup = silence_fd(2);
    _initClIcd_no_inline();
    restore_fd(1, out_backup);
    restore_fd(2, err_backup);

    let mut layer = _first_layer;
    while !layer.is_null() {
        let name = if (*layer).library_name.is_null() {
            String::new()
        } else {
            CStr::from_ptr((*layer).library_name).to_string_lossy().into_owned()
        };
        println!("{}:", name);
        if let Some(info) = (*layer).layer_info_fn_ptr {
            let mut api_version: cl_layer_api_version = 0;
            let error = info(
                CL_LAYER_API_VERSION,
                size_of::<cl_layer_api_version>(),
                &mut api_version as *mut cl_layer_api_version as *mut c_void,
                null_mut(),
            );
            if error == CL_SUCCESS {
                println!("\tCL_LAYER_API_VERSION: {}", api_version);
            }
            let mut size: usize = 0;
            let error = info(CL_LAYER_NAME, 0, null_mut(), &mut size);
            if error == CL_SUCCESS {
                let mut buffer = vec![0u8; size.max(1)];
                let error = info(
                    CL_LAYER_NAME,
                    size,
                    buffer.as_mut_ptr() as *mut c_void,
                    null_mut(),
                );
                if error == CL_SUCCESS {
                    let cname = CStr::from_ptr(buffer.as_ptr() as *const c_char);
                    println!("\tCL_LAYER_NAME: {}", cname.to_string_lossy());
                }
            }
        }
        layer = (*layer).next_layer;
    }

    let _ = std::io::stdout().flush();
    let out_backup = silence_fd(1);
    let err_backup = silence_fd(2);
    _deinitClIcd_no_inline();
    restore_fd(1, out_backup);
    restore_fd(2, err_backup);
    0
}

// Run deinitialization when the shared library is unloaded.  The C loader
// uses a destructor for this; the Rust standard library has no equivalent,
// so we place a function pointer in the platform's fini array.
extern "C" fn ocl_icd_destructor() {
    unsafe { _deinitClIcd_no_inline() };
}

#[cfg(target_os = "linux")]
#[link_section = ".fini_array"]
#[used]
static DESTRUCTOR: extern "C" fn() = ocl_icd_destructor;

#[cfg(target_os = "macos")]
#[link_section = "__DATA,__mod_term_func"]
#[used]
static DESTRUCTOR: extern "C" fn() = ocl_icd_destructor;

// A build-time gate used by the testsuite and CI to prove that the Rust
// loader, rather than the C loader, is the library under test.
#[no_mangle]
pub static ocl_icd_rust_loader_marker: [u8; 33] =
    *b"OCL-ICD-RUST-LOADER-MARKER-v1\0\0\0\0";
