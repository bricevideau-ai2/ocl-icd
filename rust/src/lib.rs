#![deny(unsafe_op_in_unsafe_fn)]
#![allow(
    non_snake_case, non_camel_case_types, non_upper_case_globals,
    dead_code, unused_variables, unused_assignments, unused_unsafe,
    improper_ctypes, clippy::missing_safety_doc
)]

//! A Rust port of the ocl-icd OpenCL ICD loader.
//!
//! The public entry points and the dispatch table layout are generated from
//! `ocl_interface.yaml` by `rust/gen_rust.rb`, using the same database as the
//! C implementation.  Unsafe code is confined to the `ffi` module and the
//! generated C ABI entry points; loader state and discovery logic are safe
//! Rust.

pub mod ffi;
pub mod loader;
pub mod sync;
pub mod generated {
    include!(concat!(env!("OUT_DIR"), "/generated.rs"));
}

pub use generated::*;
pub use loader::debug_trace;

use std::os::raw::{c_char, c_int, c_uint, c_void};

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


#[macro_export]
macro_rules! debug {
    ($mask:expr, $($arg:tt)*) => {{
        if $crate::loader::debug_enabled($mask) {
            eprintln!("ocl-icd: {}", format_args!($($arg)*));
        }
    }};
}

// Run deinitialization when the shared library is unloaded.  The C loader
// uses a destructor for this; the Rust standard library has no equivalent,
// so we place a function pointer in the platform's fini array.
extern "C" fn ocl_icd_destructor() {
    loader::_destroyClIcd();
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
