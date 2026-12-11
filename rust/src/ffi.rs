//! FFI boundary layer.
//!
//! Every raw pointer dereference, `dlopen`/`dlsym` call and libc interaction
//! in the loader is contained in this module (or in the small macros it
//! exports).  The rest of the crate operates on the safe wrappers and macros
//! defined here.

use std::ffi::CString;
use std::mem::transmute_copy;
use std::os::raw::{c_char, c_int, c_long, c_void};
use std::ptr::null_mut;

use crate::loader;
use crate::*;

/// Call an unsafe C function pointer.
macro_rules! ffi_call {
    ($f:expr $(, $arg:expr)* $(,)?) => {{
        // SAFETY: the caller guarantees that the function pointer is valid
        // and that the arguments satisfy the callee's C contract.
        unsafe { $f($($arg),*) }
    }};
}
pub(crate) use ffi_call;

/// Read a raw pointer.
macro_rules! ffi_read {
    ($p:expr) => {{
        // SAFETY: the caller guarantees that the pointer is valid for reads.
        unsafe { *$p }
    }};
}
pub(crate) use ffi_read;

/// Write a raw pointer.
macro_rules! ffi_write {
    ($p:expr, $v:expr) => {{
        // SAFETY: the caller guarantees that the pointer is valid for writes.
        unsafe { *$p = $v }
    }};
}
pub(crate) use ffi_write;

/// Borrow a raw pointer.
macro_rules! ffi_ref {
    ($p:expr) => {{
        // SAFETY: the caller guarantees that the pointer is non-null, aligned
        // and valid for the lifetime of the returned reference.
        unsafe { &*$p }
    }};
}
pub(crate) use ffi_ref;

/// Allocate an all-zero value.
macro_rules! ffi_zeroed {
    () => {{
        // SAFETY: the caller guarantees that an all-zero bit pattern is valid
        // for the inferred type.
        unsafe { std::mem::zeroed() }
    }};
}
pub(crate) use ffi_zeroed;

/// Copy bytes into a C buffer.
macro_rules! copy_to_raw {
    ($dst:expr, $src:expr) => {{
        // SAFETY: the caller guarantees that the destination is valid for
        // `$src.len()` bytes and does not overlap the source.
        unsafe {
            std::ptr::copy_nonoverlapping($src.as_ptr(), $dst as *mut u8, $src.len())
        }
    }};
}
pub(crate) use copy_to_raw;

/// Borrow a NUL-terminated C string.
macro_rules! cstr_bytes {
    ($p:expr) => {{
        // SAFETY: the caller guarantees that the pointer refers to a valid
        // NUL-terminated string.
        unsafe { ::std::ffi::CStr::from_ptr($p).to_bytes() }
    }};
}
pub(crate) use cstr_bytes;

/// Resolve a typed function from a raw address.
macro_rules! fn_from_addr_typed {
    ($addr:expr, $ty:ty) => {{
        // SAFETY: the caller guarantees that the address is null or a valid
        // entry point whose signature is exactly `$ty`.
        unsafe { $crate::ffi::fn_from_addr::<$ty>($addr) }
    }};
}
pub(crate) use fn_from_addr_typed;

/// Resolve a typed function from a library symbol.
macro_rules! dlsym_fn {
    ($handle:expr, $name:literal, $ty:ty) => {{
        // SAFETY: the caller passes a live library handle, a NUL-terminated
        // symbol name and the exact type of that symbol.
        unsafe { $handle.dlsym_typed::<$ty>($name) }
    }};
}
pub(crate) use dlsym_fn;

/// Obtain the dispatch table for an OpenCL object.
macro_rules! dispatch_for {
    ($obj:expr) => {{
        // SAFETY: the caller guarantees that the object is a valid OpenCL
        // object whose vendor library is still loaded.
        unsafe { $crate::ffi::dispatch_for_object_raw($obj) }
    }};
}
pub(crate) use dispatch_for;

/// Define an OpenCL C function pointer type.
macro_rules! ffi_fn_type {
    ($name:ident($($ty:ty),* $(,)?) -> $ret:ty) => {
        pub type $name = unsafe extern "system" fn($($ty),*) -> $ret;
    };
    ($name:ident($($ty:ty),* $(,)?)) => {
        pub type $name = unsafe extern "system" fn($($ty),*);
    };
}
pub(crate) use ffi_fn_type;

/// Type of an unimplemented dispatch slot.
pub type UnknownDispatchFn = unsafe extern "system" fn() -> cl_int;

// Callback types used by the OpenCL API.
pub type ContextNotifyFn =
    unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void);
pub type ProgramNotifyFn = unsafe extern "system" fn(cl_program, *mut c_void);
pub type NativeKernelFn = unsafe extern "system" fn(*mut c_void);
pub type EventNotifyFn = unsafe extern "system" fn(cl_event, i32, *mut c_void);
pub type MemObjectNotifyFn = unsafe extern "system" fn(cl_mem, *mut c_void);
pub type SVMFreeFn =
    unsafe extern "system" fn(cl_command_queue, u32, *mut *mut c_void, *mut c_void);
pub type ContextDestructorFn = unsafe extern "system" fn(cl_context, *mut c_void);

/// Define an OpenCL C ABI entry point.
macro_rules! ffi_fn {
    ($(#[$meta:meta])* fn $name:ident($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty {
        $($body:tt)*
    }) => {
        $(#[$meta])*
        // SAFETY: generated C ABI entry point.  The caller must uphold the
        // OpenCL argument contract.
        pub unsafe extern "system" fn $name($($arg : $ty),*) -> $ret {
            $($body)*
        }
    };
}
pub(crate) use ffi_fn;

/// Convert a raw address to a typed function pointer.
///
/// # Safety
/// `addr` must be null or a valid entry point with the exact signature of `T`.
// SAFETY: the caller guarantees that `T` is a function pointer type and the
// address is null or a valid entry point with that exact signature.
pub(crate) unsafe fn fn_from_addr<T: Copy>(addr: *mut c_void) -> Option<T> {
    if addr.is_null() {
        None
    } else {
        // SAFETY: the caller guarantees that `T` is a function pointer type
        // and that `addr` is a valid entry point with that signature.
        unsafe { Some(transmute_copy(&addr)) }
    }
}

/// A dynamically loaded library handle.
pub(crate) struct DlHandle {
    raw: *mut c_void,
}

// SAFETY: dlopen handles are process-wide resources.  The loader serializes
// access to them with its state lock.
unsafe impl Send for DlHandle {}
// SAFETY: the handle value is immutable; closing is serialized by the loader.
unsafe impl Sync for DlHandle {}

impl DlHandle {
    pub(crate) fn open(path: &[u8]) -> Option<Self> {
        with_cpath(path, |cpath| {
            let raw = ffi_call!(libc::dlopen, cpath, libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if raw.is_null() {
                None
            } else {
                Some(Self { raw })
            }
        })
    }

    pub(crate) fn as_raw(&self) -> *mut c_void {
        self.raw
    }

    pub(crate) fn close(&mut self) {
        if !self.raw.is_null() {
            ffi_call!(libc::dlclose, self.raw);
            self.raw = null_mut();
        }
    }

    pub(crate) fn leak(&mut self) {
        self.raw = null_mut();
    }

    /// Resolve a raw symbol address.
    ///
    /// # Safety
    /// `name` must be a NUL-terminated symbol name.
    // SAFETY: the caller guarantees the symbol name is NUL-terminated and the
    // handle is live.
    pub(crate) unsafe fn dlsym_raw(&self, name: &[u8]) -> *mut c_void {
        ffi_call!(libc::dlsym, self.raw, name.as_ptr() as *const c_char)
    }

    /// Resolve a typed function symbol.
    ///
    /// # Safety
    /// `name` must be NUL-terminated and the symbol must have the exact
    /// signature of `T`.
    // SAFETY: the caller guarantees the symbol name is NUL-terminated and the
    // symbol has the exact signature of `T`.
    pub(crate) unsafe fn dlsym_typed<T: Copy>(&self, name: &[u8]) -> Option<T> {
        ffi_call!(fn_from_addr::<T>, ffi_call!(DlHandle::dlsym_raw, self, name))
    }
}

impl Drop for DlHandle {
    fn drop(&mut self) {
        self.close();
    }
}

/// A vendor platform handle.
#[derive(Copy, Clone)]
pub(crate) struct PlatformPtr(cl_platform_id);

// SAFETY: platform handles are process-wide values.  The loader keeps the
// owning vendor loaded and serializes access with its state lock.
unsafe impl Send for PlatformPtr {}
// SAFETY: the handle value is immutable; the loader serializes access.
unsafe impl Sync for PlatformPtr {}

impl PlatformPtr {
    /// Wrap a raw platform handle.
    ///
    /// # Safety
    /// `raw` must be a platform handle returned by a loaded vendor.
    // SAFETY: the caller guarantees `raw` is a platform handle returned by a
    // loaded vendor.
    pub(crate) unsafe fn from_raw(raw: cl_platform_id) -> Self {
        Self(raw)
    }

    pub(crate) fn as_raw(self) -> cl_platform_id {
        self.0
    }
}

/// Convert a vendor-provided platform array to safe handles.
pub(crate) fn platforms_from_raw(raw: &[cl_platform_id]) -> Vec<PlatformPtr> {
    raw.iter()
        .map(|&p| {
            // SAFETY: the values came from clIcdGetPlatformIDsKHR, whose
            // contract requires valid platform handles.
            unsafe { PlatformPtr::from_raw(p) }
        })
        .collect()
}

/// Check the `cl_khr_icd2` tag on a vendor platform.
pub(crate) fn khr_icd2_has_tag(pid: PlatformPtr) -> bool {
    let pid = pid.as_raw();
    if pid.is_null() {
        return false;
    }
    let dispatch = ffi_ref!(pid).dispatch;
    if dispatch.is_null() {
        return false;
    }
    ffi_ref!(dispatch).clGetPlatformIDs.map_or(0, |f| f as usize) == CL_ICD2_TAG_KHR
}

/// Check the `clUnloadCompiler` tag of a `cl_khr_icd2` platform.
pub(crate) fn khr_icd2_has_unload_compiler_tag(pid: PlatformPtr) -> bool {
    let pid = pid.as_raw();
    if pid.is_null() {
        return false;
    }
    let dispatch = ffi_ref!(pid).dispatch;
    if dispatch.is_null() {
        return false;
    }
    ffi_ref!(dispatch).clUnloadCompiler.map_or(0, |f| f as usize) == CL_ICD2_TAG_KHR
}

/// Resolve the dispatch table for a raw OpenCL object.
///
/// # Safety
/// `object` must be a valid OpenCL object whose vendor library is loaded.
// SAFETY: the caller guarantees `object` is a valid OpenCL object whose
// vendor library is loaded.
pub(crate) unsafe fn dispatch_for_object_raw(object: *mut c_void) -> *mut _cl_icd_dispatch {
    // SAFETY: forwarded from the caller.
    unsafe {
        let dispatch = *(object as *mut *mut _cl_icd_dispatch);
        if (*dispatch).clGetPlatformIDs.map_or(0, |f| f as usize) == CL_ICD2_TAG_KHR {
            let disp_data = *((object as *mut *mut c_void).add(1)) as *mut _cl_disp_data;
            &mut (*disp_data).dispatch
        } else {
            dispatch
        }
    }
}

/// Resolve the dispatch table for a vendor platform handle.
pub(crate) fn dispatch_for_platform(pid: PlatformPtr) -> *mut _cl_icd_dispatch {
    ffi_call!(dispatch_for_object_raw, pid.as_raw() as *mut c_void)
}

/// Read an environment variable as bytes.
pub(crate) fn getenv_bytes(name: &[u8]) -> Option<Vec<u8>> {
    debug_assert_eq!(name.last(), Some(&0));
    let ptr = ffi_call!(libc::getenv, name.as_ptr() as *const c_char);
    if ptr.is_null() {
        None
    } else {
        Some(cstr_bytes!(ptr).to_vec())
    }
}

/// Run a closure with a NUL-terminated path.
pub(crate) fn with_cpath<T>(path: &[u8], f: impl FnOnce(*const c_char) -> T) -> T {
    let len = path.iter().position(|&b| b == 0).unwrap_or(path.len());
    let mut buf = Vec::with_capacity(len + 1);
    buf.extend_from_slice(&path[..len]);
    buf.push(0);
    f(buf.as_ptr() as *const c_char)
}

/// Read the first line of an ICD/layer file.
pub(crate) fn read_first_line(path: &[u8]) -> Option<Vec<u8>> {
    with_cpath(path, |cpath| {
        let file = ffi_call!(libc::fopen, cpath, b"rb\0".as_ptr() as *const c_char);
        if file.is_null() {
            return None;
        }
        if ffi_call!(libc::fseek, file, 0, libc::SEEK_END) != 0 {
            ffi_call!(libc::fclose, file);
            return None;
        }
        let length = ffi_call!(libc::ftell, file);
        if length <= 0 {
            ffi_call!(libc::fclose, file);
            return None;
        }
        ffi_call!(libc::fseek, file, 0, libc::SEEK_SET);
        let mut buf = vec![0u8; length as usize + 1];
        let read = ffi_call!(
            libc::fread,
            buf.as_mut_ptr() as *mut c_void,
            1,
            length as usize,
            file
        );
        ffi_call!(libc::fclose, file);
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

/// Read directory entry names.
pub(crate) fn read_dir_names(path: &[u8]) -> Option<Vec<Vec<u8>>> {
    with_cpath(path, |cpath| {
        let dir = ffi_call!(libc::opendir, cpath);
        if dir.is_null() {
            return None;
        }
        let mut names = Vec::new();
        loop {
            let ent = ffi_call!(libc::readdir, dir);
            if ent.is_null() {
                break;
            }
            let name = cstr_bytes!(ffi_ref!(ent).d_name.as_ptr()).to_vec();
            names.push(name);
        }
        ffi_call!(libc::closedir, dir);
        Some(names)
    })
}

/// Return `(exists, is_dir)` for a path.
pub(crate) fn stat_path(path: &[u8]) -> (bool, bool) {
    with_cpath(path, |cpath| {
        let mut st: libc::stat = ffi_zeroed!();
        if ffi_call!(libc::stat, cpath, &mut st) == 0 {
            // mode_t is u32 on Linux but u16 on macOS.
            let mode: libc::mode_t = st.st_mode;
            let is_dir = (mode & libc::S_IFMT) == libc::S_IFDIR;
            (true, is_dir)
        } else {
            (false, false)
        }
    })
}

/// Compare two paths with the C locale's `strcoll`.
pub(crate) fn strcoll_compare(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    let ca = CString::new(a).unwrap();
    let cb = CString::new(b).unwrap();
    ffi_call!(libc::strcoll, ca.as_ptr(), cb.as_ptr()).cmp(&0)
}

/// Parse an environment value with C `strtol` semantics.
pub(crate) fn parse_c_long(value: &[u8]) -> Option<c_long> {
    if value.is_empty() {
        return None;
    }
    let cvalue = CString::new(value).ok()?;
    let mut end: *mut c_char = null_mut();
    let num = ffi_call!(libc::strtol, cvalue.as_ptr(), &mut end, 10);
    if end == cvalue.as_ptr() as *mut c_char {
        return None;
    }
    if ffi_read!(end) != 0 {
        return None;
    }
    Some(num)
}

/// Resolve a symbol using dlsym first, then the ICD's extension function.
pub(crate) fn get_function_addr(
    handle: &DlHandle,
    ext_fn: Option<clGetExtensionFunctionAddress_fn>,
    name: &'static [u8],
) -> *mut c_void {
    debug_assert_eq!(name.last(), Some(&0));
    let addr1 = ffi_call!(DlHandle::dlsym_raw, handle, name);
    if addr1.is_null() {
        debug!(1, "Missing global symbol '{}' in ICD, should be skipped", String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]));
    }
    let mut addr2: *mut c_void = null_mut();
    if let Some(ext) = ext_fn {
        addr2 = ffi_call!(ext, name.as_ptr() as *const c_char);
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

/// Look up a loader-provided extension function by name.
pub(crate) fn lookup_extension_function(name: &[u8]) -> Option<*mut c_void> {
    if name.len() > 3 && (name.ends_with(b"KHR") || name.ends_with(b"EXT")) {
        for desc in function_description() {
            if desc.name.is_empty() {
                break;
            }
            if desc.name == name {
                return Some(desc.addr as *mut c_void);
            }
        }
    }
    None
}

/// `clGetICDLoaderInfoOCLICD` implementation.
///
/// # Safety
/// The caller must provide valid pointers for the non-null out-parameters.
// SAFETY: the caller upholds the OpenCL output-pointer contract.
pub(crate) unsafe extern "system" fn clGetICDLoaderInfoOCLICD(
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
        // SAFETY: the caller guarantees the output buffer is large enough.
        copy_to_raw!(param_value, string);
    }
    if !param_value_size_ret.is_null() {
        // SAFETY: the caller guarantees the size pointer is valid.
        ffi_write!(param_value_size_ret, string.len());
    }
    CL_SUCCESS
}

/// `clGetExtensionFunctionAddress` body.
///
/// # Safety
/// `func_name` must be null or a valid NUL-terminated string.
// SAFETY: `func_name` is null or a valid NUL-terminated string.
pub(crate) unsafe fn clGetExtensionFunctionAddress_body(
    func_name: *const c_char,
) -> *mut c_void {
    if func_name.is_null() {
        return null_mut();
    }
    let name = cstr_bytes!(func_name);
    if let Some(addr) = lookup_extension_function(name) {
        return addr;
    }
    let matched = loader::with_read_state(|state| {
        for platform in &state.picds {
            let suffix = platform.extension_suffix.as_bytes();
            if suffix.len() > name.len() {
                continue;
            }
            if name[name.len() - suffix.len()..] == *suffix {
                return Some(state.icds[platform.vicd_index].ext_fn_ptr);
            }
        }
        None
    });
    match matched {
        Some(Some(ext)) => {
            // The state lock is not held here because the vendor may call
            // back into the loader.
            return ffi_call!(ext, func_name);
        }
        Some(None) => return null_mut(),
        None => {}
    }
    if name == b"clGetICDLoaderInfoOCLICD" {
        return clGetICDLoaderInfoOCLICD as *mut c_void;
    }
    null_mut()
}

/// `clGetPlatformIDs` body.
///
/// # Safety
/// The caller must provide valid pointers for the non-null out-parameters.
// SAFETY: the caller upholds the OpenCL output-pointer contract.
pub(crate) unsafe fn clGetPlatformIDs_body(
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
    let state = match hot_state() {
        Some(state) if !state.platform_ids.is_empty() => state,
        _ => {
            if !num_platforms.is_null() {
                // SAFETY: the caller guarantees the out-pointer is valid.
                ffi_write!(num_platforms, 0);
            }
            return CL_PLATFORM_NOT_FOUND_KHR;
        }
    };
    if !num_platforms.is_null() {
        // SAFETY: the caller guarantees the out-pointer is valid.
        ffi_write!(num_platforms, state.platform_ids.len() as cl_uint);
    }
    if !platforms.is_null() {
        let n = state.platform_ids.len().min(num_entries as usize);
        for i in 0..n {
            // SAFETY: the caller guarantees the output array has room for
            // `num_entries` platform handles.
            ffi_write!(platforms.add(i), state.platform_ids[i].as_raw());
        }
    }
    CL_SUCCESS
}

/// Write an OpenCL error code if the out-pointer is non-null.
pub(crate) fn set_err(errcode_ret: *mut cl_int, code: cl_int) {
    if !errcode_ret.is_null() {
        // SAFETY: the caller guarantees the out-pointer is valid.
        ffi_write!(errcode_ret, code);
    }
}

/// `clCreateContext` body.
///
/// # Safety
/// The caller must provide valid OpenCL handles and property/device arrays.
// SAFETY: the caller provides valid handles, a terminated property list and
// a device array of the stated length.
pub(crate) unsafe fn clCreateContext_body(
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
        loop {
            // SAFETY: the caller guarantees a zero-terminated property list.
            let key = ffi_read!(properties.add(i));
            if key == 0 {
                break;
            }
            if key == CL_CONTEXT_PLATFORM {
                // SAFETY: CL_CONTEXT_PLATFORM is followed by a value.
                let platform = ffi_read!(properties.add(i + 1)) as cl_platform_id;
                if platform.is_null() {
                    set_err(errcode_ret, CL_INVALID_PLATFORM);
                    return null_mut();
                }
                if !loader::platform_is_valid(platform) {
                    set_err(errcode_ret, CL_INVALID_PLATFORM);
                    return null_mut();
                }
                let dispatch = dispatch_for!(platform as *mut c_void);
                return ffi_call!(
                    ffi_ref!(dispatch).clCreateContext.unwrap(),
                    properties,
                    num_devices,
                    devices,
                    pfn_notify,
                    user_data,
                    errcode_ret
                );
            }
            i += 2;
        }
    }
    if devices.is_null() || num_devices == 0 {
        set_err(errcode_ret, CL_INVALID_VALUE);
        return null_mut();
    }
    // SAFETY: the caller guarantees `devices` points to `num_devices` entries.
    if ffi_read!(devices).is_null() {
        set_err(errcode_ret, CL_INVALID_DEVICE);
        return null_mut();
    }
    let dispatch = dispatch_for!(ffi_read!(devices) as *mut c_void);
    ffi_call!(
        ffi_ref!(dispatch).clCreateContext.unwrap(),
        properties,
        num_devices,
        devices,
        pfn_notify,
        user_data,
        errcode_ret
    )
}

/// `clCreateContextFromType` body.
///
/// # Safety
/// The caller must provide valid OpenCL handles and property arrays.
// SAFETY: the caller provides valid handles and a terminated property list.
pub(crate) unsafe fn clCreateContextFromType_body(
    properties: *const isize,
    device_type: cl_device_type,
    pfn_notify: Option<
        unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void),
    >,
    user_data: *mut c_void,
    errcode_ret: *mut cl_int,
) -> cl_context {
    if loader::num_picds() == 0 {
        set_err(errcode_ret, CL_INVALID_PLATFORM);
        return null_mut();
    }
    let mut i = 0usize;
    if !properties.is_null() {
        loop {
            // SAFETY: the caller guarantees a zero-terminated property list.
            let key = ffi_read!(properties.add(i));
            if key == 0 {
                break;
            }
            if key == CL_CONTEXT_PLATFORM {
                // SAFETY: CL_CONTEXT_PLATFORM is followed by a value.
                let platform = ffi_read!(properties.add(i + 1)) as cl_platform_id;
                if platform.is_null() || !loader::platform_is_valid(platform) {
                    set_err(errcode_ret, CL_INVALID_PLATFORM);
                    return null_mut();
                }
                let dispatch = dispatch_for!(platform as *mut c_void);
                return ffi_call!(
                    ffi_ref!(dispatch).clCreateContextFromType.unwrap(),
                    properties,
                    device_type,
                    pfn_notify,
                    user_data,
                    errcode_ret
                );
            }
            i += 2;
        }
    } else {
        let default_platform = loader::default_platform_raw();
        if default_platform.is_null() {
            set_err(errcode_ret, CL_INVALID_PLATFORM);
            return null_mut();
        }
        let dispatch = dispatch_for!(default_platform as *mut c_void);
        return ffi_call!(
            ffi_ref!(dispatch).clCreateContextFromType.unwrap(),
            properties,
            device_type,
            pfn_notify,
            user_data,
            errcode_ret
        );
    }
    set_err(errcode_ret, CL_INVALID_PLATFORM);
    null_mut()
}

/// `clGetGLContextInfoKHR` body.
///
/// # Safety
/// The caller must provide a valid property array.
// SAFETY: the caller provides a valid terminated property list.
pub(crate) unsafe fn clGetGLContextInfoKHR_body(
    properties: *const isize,
    param_name: cl_uint,
    param_value_size: usize,
    param_value: *mut c_void,
    param_value_size_ret: *mut usize,
) -> cl_int {
    let mut i = 0usize;
    if !properties.is_null() {
        loop {
            // SAFETY: the caller guarantees a zero-terminated property list.
            let key = ffi_read!(properties.add(i));
            if key == 0 {
                break;
            }
            if key == CL_CONTEXT_PLATFORM {
                // SAFETY: CL_CONTEXT_PLATFORM is followed by a value.
                let platform = ffi_read!(properties.add(i + 1)) as cl_platform_id;
                if platform.is_null() || !loader::platform_is_valid(platform) {
                    return CL_INVALID_PLATFORM;
                }
                let dispatch = dispatch_for!(platform as *mut c_void);
                return ffi_call!(
                    ffi_ref!(dispatch).clGetGLContextInfoKHR.unwrap(),
                    properties,
                    param_name,
                    param_value_size,
                    param_value,
                    param_value_size_ret
                );
            }
            i += 2;
        }
    }
    CL_INVALID_PLATFORM
}

/// `clWaitForEvents` body.
///
/// # Safety
/// The caller must provide a valid event array.
// SAFETY: the caller provides an event array of the stated length.
pub(crate) unsafe fn clWaitForEvents_body(
    num_events: cl_uint,
    event_list: *const cl_event,
) -> cl_int {
    if num_events == 0 || event_list.is_null() {
        return CL_INVALID_VALUE;
    }
    // SAFETY: the caller guarantees `event_list` has `num_events` entries.
    if ffi_read!(event_list).is_null() {
        return CL_INVALID_EVENT;
    }
    let dispatch = dispatch_for!(ffi_read!(event_list) as *mut c_void);
    ffi_call!(
        ffi_ref!(dispatch).clWaitForEvents.unwrap(),
        num_events,
        event_list
    )
}

/// C `atoi` on an environment value.
pub(crate) fn atoi_bytes(value: &[u8]) -> c_int {
    let cvalue = CString::new(value).unwrap();
    ffi_call!(libc::atoi, cvalue.as_ptr())
}

/// Last `dlerror` message, if any.
pub(crate) fn dlerror_message() -> Option<String> {
    let ptr = ffi_call!(libc::dlerror);
    if ptr.is_null() {
        None
    } else {
        Some(cstr_bytes!(ptr).to_vec())
            .map(|v| String::from_utf8_lossy(&v).into_owned())
    }
}

/// Redirect a file descriptor to `/dev/null`, returning a backup.
pub(crate) fn silence_fd(fd: c_int) -> c_int {
    let backup = ffi_call!(libc::dup, fd);
    let nullfd = ffi_call!(
        libc::open,
        b"/dev/null\0".as_ptr() as *const c_char,
        libc::O_WRONLY
    );
    if nullfd >= 0 {
        ffi_call!(libc::dup2, nullfd, fd);
        ffi_call!(libc::close, nullfd);
    }
    backup
}

/// Restore a file descriptor previously saved by `silence_fd`.
pub(crate) fn restore_fd(fd: c_int, backup: c_int) {
    if backup >= 0 {
        ffi_call!(libc::dup2, backup, fd);
        ffi_call!(libc::close, backup);
    }
}

/// Dispatch source for the lock-free hot state.
pub(crate) enum LayerDispatch {
    None,
    Deinit,
    Owned(Box<_cl_icd_dispatch>),
}

impl LayerDispatch {
    pub(crate) fn get(&self) -> Option<&_cl_icd_dispatch> {
        match self {
            LayerDispatch::None => None,
            LayerDispatch::Deinit => Some(&deinit_dispatch),
            LayerDispatch::Owned(dispatch) => Some(dispatch),
        }
    }
}

/// Immutable snapshot used by the dispatch hot path.
pub(crate) struct HotState {
    pub(crate) layer_dispatch: LayerDispatch,
    pub(crate) platform_ids: Vec<PlatformPtr>,
}

static DEINIT_HOT_STATE: HotState = HotState {
    layer_dispatch: LayerDispatch::Deinit,
    platform_ids: Vec::new(),
};

static HOT_STATE: std::sync::atomic::AtomicPtr<HotState> =
    std::sync::atomic::AtomicPtr::new(null_mut());
static OWNED_HOT_STATE: std::sync::atomic::AtomicPtr<HotState> =
    std::sync::atomic::AtomicPtr::new(null_mut());

/// Return the currently published hot state, if any.
pub(crate) fn hot_state() -> Option<&'static HotState> {
    let ptr = HOT_STATE.load(std::sync::atomic::Ordering::Acquire);
    if ptr.is_null() {
        None
    } else {
        // SAFETY: the active pointer is either the immutable owned snapshot,
        // which is not freed until after the pointer is cleared at unload,
        // or the static deinit snapshot.
        unsafe { Some(&*ptr) }
    }
}

/// Publish a newly built hot state.
pub(crate) fn publish_hot_state(
    layer_dispatch: LayerDispatch,
    platform_ids: Vec<PlatformPtr>,
) {
    debug_assert!(OWNED_HOT_STATE
        .load(std::sync::atomic::Ordering::Acquire)
        .is_null());
    let state = Box::new(HotState {
        layer_dispatch,
        platform_ids,
    });
    let ptr = Box::into_raw(state);
    OWNED_HOT_STATE.store(ptr, std::sync::atomic::Ordering::Release);
    HOT_STATE.store(ptr, std::sync::atomic::Ordering::Release);
}

/// Switch the hot path to the static deinit state.
pub(crate) fn activate_deinit_hot_state() {
    HOT_STATE.store(
        &DEINIT_HOT_STATE as *const HotState as *mut HotState,
        std::sync::atomic::Ordering::Release,
    );
}

/// Clear and free the owned hot state.  Called only when the library is
/// being unloaded, after no further API calls can occur.
pub(crate) fn free_hot_state() {
    HOT_STATE.store(
        null_mut(),
        std::sync::atomic::Ordering::Release,
    );
    let ptr = OWNED_HOT_STATE.swap(null_mut(), std::sync::atomic::Ordering::Acquire);
    if !ptr.is_null() {
        // SAFETY: `ptr` came from `Box::into_raw` in `publish_hot_state` and
        // the active pointer has just been cleared.
        unsafe {
            drop(Box::from_raw(ptr));
        }
    }
}
