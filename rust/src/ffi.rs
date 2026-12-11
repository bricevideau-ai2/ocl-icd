//! FFI boundary layer.
//!
//! Every raw pointer dereference, `dlopen`/`dlsym` call and libc interaction
//! in the loader is either in this module or in an explicit `unsafe` block
//! at the call site in `loader`/`generated`.  There are no macros hiding
//! unsafe operations: `grep -n unsafe` shows every site.

use std::ffi::{CStr, CString};
use std::mem::transmute_copy;
use std::os::raw::{c_char, c_int, c_long, c_void};
use std::ptr::null_mut;

use crate::loader;
use crate::*;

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
            // SAFETY: cpath is a NUL-terminated path built by with_cpath;
            // dlopen does not retain it after returning.
            let raw = unsafe { libc::dlopen(cpath, libc::RTLD_LAZY | libc::RTLD_LOCAL) };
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
            // SAFETY: raw is a live dlopen handle and is cleared immediately
            // afterwards, so it cannot be closed twice.
            unsafe { libc::dlclose(self.raw) };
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
        // SAFETY: the caller guarantees name is NUL-terminated and self is
        // a live dlopen handle.
        unsafe { libc::dlsym(self.raw, name.as_ptr() as *const c_char) }
    }

    /// Resolve a typed function symbol.
    ///
    /// # Safety
    /// `name` must be NUL-terminated and the symbol must have the exact
    /// signature of `T`.
    // SAFETY: the caller guarantees the symbol name is NUL-terminated and the
    // symbol has the exact signature of `T`.
    pub(crate) unsafe fn dlsym_typed<T: Copy>(&self, name: &[u8]) -> Option<T> {
        // SAFETY: the caller guarantees name is NUL-terminated, self is a
        // live dlopen handle, and the symbol has the exact signature of T.
        unsafe { fn_from_addr::<T>(DlHandle::dlsym_raw(self, name)) }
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
///
/// # Safety
/// Every entry of `raw` must be a platform handle returned by a loaded
/// vendor's clIcdGetPlatformIDsKHR.
pub(crate) unsafe fn platforms_from_raw(raw: &[cl_platform_id]) -> Vec<PlatformPtr> {
    raw.iter()
        .map(|&p| {
            // SAFETY: p is an entry of raw, and the caller guarantees every
            // entry is a live platform handle returned by the vendor.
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
    // SAFETY: PlatformPtr values are only created from live vendor platforms
    // by platforms_from_raw; the vendor remains loaded while the handle is
    // reachable from loader state.
    let dispatch = unsafe { (*pid).dispatch };
    if dispatch.is_null() {
        return false;
    }
    // SAFETY: dispatch is the vendor's dispatch table for this platform.
    unsafe { (*dispatch).clGetPlatformIDs }.map_or(0, |f| f as usize) == CL_ICD2_TAG_KHR
}

/// Check the `clUnloadCompiler` tag of a `cl_khr_icd2` platform.
pub(crate) fn khr_icd2_has_unload_compiler_tag(pid: PlatformPtr) -> bool {
    let pid = pid.as_raw();
    if pid.is_null() {
        return false;
    }
    // SAFETY: PlatformPtr values are only created from live vendor platforms
    // by platforms_from_raw; the vendor remains loaded while the handle is
    // reachable from loader state.
    let dispatch = unsafe { (*pid).dispatch };
    if dispatch.is_null() {
        return false;
    }
    // SAFETY: dispatch is the vendor's dispatch table for this platform.
    unsafe { (*dispatch).clUnloadCompiler }.map_or(0, |f| f as usize) == CL_ICD2_TAG_KHR
}

/// Resolve the dispatch table for a raw OpenCL object.
///
/// # Safety
/// `object` must be a valid OpenCL object whose vendor library is loaded.
// SAFETY: the caller guarantees `object` is a valid OpenCL object whose
// vendor library is loaded.
pub(crate) unsafe fn dispatch_for_object_raw(object: *mut c_void) -> *mut _cl_icd_dispatch {
    // SAFETY: the caller guarantees object is a valid OpenCL object whose
    // first word is the vendor dispatch table; for cl_khr_icd2 objects the
    // second word points to a loader-owned _cl_disp_data.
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
    // SAFETY: PlatformPtr values are only created from live vendor platforms
    // by platforms_from_raw.
    unsafe { dispatch_for_object_raw(pid.as_raw() as *mut c_void) }
}

/// Read an environment variable as bytes.
pub(crate) fn getenv_bytes(name: &[u8]) -> Option<Vec<u8>> {
    // Validate the C-string precondition in safe code; the caller's slice
    // may be arbitrary bytes.
    name.iter().position(|&b| b == 0)?;
    // SAFETY: `name` contains a NUL terminator, and getenv returns either
    // null or a pointer to a NUL-terminated string owned by the environment.
    let ptr = unsafe { libc::getenv(name.as_ptr() as *const c_char) };
    if ptr.is_null() {
        None
    } else {
        // SAFETY: getenv returned a non-null pointer to a valid C string.
        Some(unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec())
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
        // SAFETY: cpath is a NUL-terminated path built by with_cpath.  The
        // FILE is owned by this function and closed on every path; the
        // buffer is sized from the file length and fread's count.
        unsafe {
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
            let read =
                libc::fread(buf.as_mut_ptr() as *mut c_void, 1, length as usize, file);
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
        }
    })
}

/// Read directory entry names.
pub(crate) fn read_dir_names(path: &[u8]) -> Option<Vec<Vec<u8>>> {
    with_cpath(path, |cpath| {
        // SAFETY: cpath is a NUL-terminated path built by with_cpath.  The
        // DIR is owned by this function and closed after the loop.  readdir
        // returns either null or a valid dirent whose d_name is
        // NUL-terminated.
        unsafe {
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
        }
    })
}

/// Return `(exists, is_dir)` for a path.
pub(crate) fn stat_path(path: &[u8]) -> (bool, bool) {
    with_cpath(path, |cpath| {
        // SAFETY: libc::stat is a plain C struct, so an all-zero value is a
        // valid initial value for stat to fill.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: cpath is a NUL-terminated path built by with_cpath and st
        // is a valid out-parameter.
        if unsafe { libc::stat(cpath, &mut st) } == 0 {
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
    // SAFETY: both CStrings are valid NUL-terminated strings.
    unsafe { libc::strcoll(ca.as_ptr(), cb.as_ptr()) }.cmp(&0)
}

/// Parse an environment value with C `strtol` semantics.
pub(crate) fn parse_c_long(value: &[u8]) -> Option<c_long> {
    if value.is_empty() {
        return None;
    }
    let cvalue = CString::new(value).ok()?;
    let mut end: *mut c_char = null_mut();
    // SAFETY: cvalue is NUL-terminated and end is a valid out-parameter.
    let num = unsafe { libc::strtol(cvalue.as_ptr(), &mut end, 10) };
    if end == cvalue.as_ptr() as *mut c_char {
        return None;
    }
    // SAFETY: strtol sets end to a position inside cvalue.
    if unsafe { *end } != 0 {
        return None;
    }
    Some(num)
}

/// Resolve a symbol using dlsym first, then the ICD's extension function.
/// Resolve an ICD entry point from dlsym or the vendor extension callback.
///
/// # Safety
/// `ext_fn` must be null or the vendor's clGetExtensionFunctionAddress entry
/// point.  `handle` must be a live dlopen handle for that vendor.
pub(crate) unsafe fn get_function_addr(
    handle: &DlHandle,
    ext_fn: Option<clGetExtensionFunctionAddress_fn>,
    name: &'static [u8],
) -> *mut c_void {
    // Validate the C-string precondition in safe code; this function is
    // safe to call with an arbitrary byte slice.
    assert!(name.contains(&0), "symbol name must be NUL-terminated");
    // SAFETY: name contains a NUL terminator (checked above) and handle is
    // a live dlopen handle.
    let addr1 = unsafe { handle.dlsym_raw(name) };
    if addr1.is_null() {
        debug!(1, "Missing global symbol '{}' in ICD, should be skipped", String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]));
    }
    let mut addr2: *mut c_void = null_mut();
    if let Some(ext) = ext_fn {
        // SAFETY: ext is the vendor's clGetExtensionFunctionAddress entry
        // point and name is NUL-terminated (checked above).
        addr2 = unsafe { ext(name.as_ptr() as *const c_char) };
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
        // SAFETY: param_value is non-null and the caller guarantees it
        // points to at least param_value_size bytes; string.len() <=
        // param_value_size was checked above.
        unsafe {
            std::ptr::copy_nonoverlapping(
                string.as_ptr(),
                param_value as *mut u8,
                string.len(),
            );
        }
    }
    if !param_value_size_ret.is_null() {
        // SAFETY: param_value_size_ret is non-null in this branch and the
        // caller guarantees it is valid for writes.
        unsafe { *param_value_size_ret = string.len() };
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
    // SAFETY: func_name was checked non-null and the C caller supplies a
    // NUL-terminated string.
    let name = unsafe { CStr::from_ptr(func_name) }.to_bytes();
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
            // SAFETY: ext is the vendor's clGetExtensionFunctionAddress
            // entry point and func_name is a valid C string.  The state lock
            // is not held here because the vendor may call back into the
            // loader.
            return unsafe { ext(func_name) };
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
                // SAFETY: num_platforms is non-null in this branch and the
                // caller guarantees it is valid for writes.
                unsafe { *num_platforms = 0 };
            }
            return CL_PLATFORM_NOT_FOUND_KHR;
        }
    };
    if !num_platforms.is_null() {
        // SAFETY: num_platforms is non-null in this branch and the caller
        // guarantees it is valid for writes.
        unsafe { *num_platforms = state.platform_ids.len() as cl_uint };
    }
    if !platforms.is_null() {
        let n = state.platform_ids.len().min(num_entries as usize);
        for i in 0..n {
            // SAFETY: platforms is non-null and the caller guarantees room
            // for num_entries cl_platform_id values; i < n <= num_entries.
            unsafe { *platforms.add(i) = state.platform_ids[i].as_raw() };
        }
    }
    CL_SUCCESS
}

/// Write an OpenCL error code if the out-pointer is non-null.
///
/// # Safety
/// `errcode_ret` must be null or a valid `cl_int` pointer supplied by the
/// OpenCL caller.
pub(crate) unsafe fn set_err(errcode_ret: *mut cl_int, code: cl_int) {
    if !errcode_ret.is_null() {
        // SAFETY: errcode_ret is non-null in this branch and the OpenCL
        // caller supplied a valid cl_int pointer.
        unsafe { *errcode_ret = code };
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
            // SAFETY: properties points to a caller-provided
            // zero-terminated property list; index i advances in key/value
            // pairs.
            let key = unsafe { *properties.add(i) };
            if key == 0 {
                break;
            }
            if key == CL_CONTEXT_PLATFORM {
                // SAFETY: CL_CONTEXT_PLATFORM is followed by a value in the
                // caller-provided property list.
                let platform = unsafe { *properties.add(i + 1) } as cl_platform_id;
                if platform.is_null() {
                    // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by the clCreateContext_body caller.
                    unsafe { set_err(errcode_ret, CL_INVALID_PLATFORM); };
                    return null_mut();
                }
                if !loader::platform_is_valid(platform) {
                    // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by the clCreateContext_body caller.
                    unsafe { set_err(errcode_ret, CL_INVALID_PLATFORM); };
                    return null_mut();
                }
                // SAFETY: platform is a valid platform handle from the
                // property list and its vendor library is loaded.
                let dispatch = unsafe { ffi::dispatch_for_object_raw(platform as *mut c_void) };
                // SAFETY: dispatch is the platform's dispatch table and the
                // caller upholds the clCreateContext argument contract.
                return unsafe {
                    (*dispatch).clCreateContext.unwrap()(
                        properties,
                        num_devices,
                        devices,
                        pfn_notify,
                        user_data,
                        errcode_ret,
                    )
                };
            }
            i += 2;
        }
    }
    if devices.is_null() || num_devices == 0 {
        // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by the clCreateContext_body caller.
        unsafe { set_err(errcode_ret, CL_INVALID_VALUE); };
        return null_mut();
    }
    // SAFETY: the caller guarantees `devices` points to `num_devices`
    // entries; reading the first entry is valid.
    if unsafe { *devices }.is_null() {
        // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by
        // the clCreateContext caller.
        unsafe { set_err(errcode_ret, CL_INVALID_DEVICE) };
        return null_mut();
    }
    // SAFETY: devices is non-null and its first entry is a valid device
    // handle whose vendor library is loaded.
    let dispatch = unsafe { ffi::dispatch_for_object_raw(*devices as *mut c_void) };
    // SAFETY: dispatch is the device's dispatch table and the caller upholds
    // the clCreateContext argument contract.
    unsafe {
        (*dispatch).clCreateContext.unwrap()(
            properties,
            num_devices,
            devices,
            pfn_notify,
            user_data,
            errcode_ret,
        )
    }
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
        // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by the clCreateContextFromType_body caller.
        unsafe { set_err(errcode_ret, CL_INVALID_PLATFORM); };
        return null_mut();
    }
    let mut i = 0usize;
    if !properties.is_null() {
        loop {
            // SAFETY: properties points to a caller-provided
            // zero-terminated property list; index i advances in key/value
            // pairs.
            let key = unsafe { *properties.add(i) };
            if key == 0 {
                break;
            }
            if key == CL_CONTEXT_PLATFORM {
                // SAFETY: CL_CONTEXT_PLATFORM is followed by a value in the
                // caller-provided property list.
                let platform = unsafe { *properties.add(i + 1) } as cl_platform_id;
                if platform.is_null() || !loader::platform_is_valid(platform) {
                    // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by the clCreateContextFromType_body caller.
                    unsafe { set_err(errcode_ret, CL_INVALID_PLATFORM); };
                    return null_mut();
                }
                // SAFETY: platform is a valid platform handle from the
                // property list and its vendor library is loaded.
                let dispatch = unsafe { ffi::dispatch_for_object_raw(platform as *mut c_void) };
                // SAFETY: dispatch is the platform's dispatch table and the
                // caller upholds the clCreateContextFromType argument
                // contract.
                return unsafe {
                    (*dispatch).clCreateContextFromType.unwrap()(
                        properties,
                        device_type,
                        pfn_notify,
                        user_data,
                        errcode_ret,
                    )
                };
            }
            i += 2;
        }
    } else {
        let default_platform = loader::default_platform_raw();
        if default_platform.is_null() {
            // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by the clCreateContextFromType_body caller.
            unsafe { set_err(errcode_ret, CL_INVALID_PLATFORM); };
            return null_mut();
        }
        // SAFETY: default_platform is a valid platform handle selected by
        // the loader and its vendor library is loaded.
        let dispatch = unsafe { ffi::dispatch_for_object_raw(default_platform as *mut c_void) };
        // SAFETY: dispatch is the platform's dispatch table and the caller
        // upholds the clCreateContextFromType argument contract.
        return unsafe {
            (*dispatch).clCreateContextFromType.unwrap()(
                properties,
                device_type,
                pfn_notify,
                user_data,
                errcode_ret,
            )
        };
    }
    // SAFETY: errcode_ret is null or a valid cl_int pointer supplied by the clCreateContextFromType_body caller.
    unsafe { set_err(errcode_ret, CL_INVALID_PLATFORM); };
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
            // SAFETY: properties points to a caller-provided
            // zero-terminated property list; index i advances in key/value
            // pairs.
            let key = unsafe { *properties.add(i) };
            if key == 0 {
                break;
            }
            if key == CL_CONTEXT_PLATFORM {
                // SAFETY: CL_CONTEXT_PLATFORM is followed by a value in the
                // caller-provided property list.
                let platform = unsafe { *properties.add(i + 1) } as cl_platform_id;
                if platform.is_null() || !loader::platform_is_valid(platform) {
                    return CL_INVALID_PLATFORM;
                }
                // SAFETY: platform is a valid platform handle from the
                // property list and its vendor library is loaded.
                let dispatch = unsafe { ffi::dispatch_for_object_raw(platform as *mut c_void) };
                // SAFETY: dispatch is the platform's dispatch table and the
                // caller upholds the clGetGLContextInfoKHR argument contract.
                return unsafe {
                    (*dispatch).clGetGLContextInfoKHR.unwrap()(
                        properties,
                        param_name,
                        param_value_size,
                        param_value,
                        param_value_size_ret,
                    )
                };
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
    if unsafe { *event_list }.is_null() {
        return CL_INVALID_EVENT;
    }
    // SAFETY: event_list is non-null and its first entry is a valid event
    // handle whose vendor library is loaded.
    let dispatch = unsafe { ffi::dispatch_for_object_raw(*event_list as *mut c_void) };
    // SAFETY: dispatch is the event's dispatch table and the caller upholds
    // the clWaitForEvents argument contract.
    unsafe {
        (*dispatch).clWaitForEvents.unwrap()(num_events, event_list)
    }
}

/// C `atoi` on an environment value.
pub(crate) fn atoi_bytes(value: &[u8]) -> c_int {
    let cvalue = CString::new(value).unwrap();
    // SAFETY: cvalue is a valid NUL-terminated CString.
    unsafe { libc::atoi(cvalue.as_ptr()) }
}

/// Last `dlerror` message, if any.
pub(crate) fn dlerror_message() -> Option<String> {
    // SAFETY: dlerror returns either null or a valid NUL-terminated string.
    let ptr = unsafe { libc::dlerror() };
    if ptr.is_null() {
        None
    } else {
        // SAFETY: dlerror returned a non-null valid C string.
        Some(unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec())
            .map(|v| String::from_utf8_lossy(&v).into_owned())
    }
}

/// Redirect a file descriptor to `/dev/null`, returning a backup.
pub(crate) fn silence_fd(fd: c_int) -> c_int {
    // SAFETY: dup is called with a caller-provided descriptor; an invalid
    // descriptor is reported by the return value, not memory unsafety.
    let backup = unsafe { libc::dup(fd) };
    // SAFETY: the path is a static NUL-terminated string; open reports
    // invalid flags/descriptors through its return value.
    let nullfd = unsafe {
        libc::open(
            b"/dev/null\0".as_ptr() as *const c_char,
            libc::O_WRONLY,
        )
    };
    if nullfd >= 0 {
        // SAFETY: nullfd is a live descriptor returned by open above.
        unsafe {
            libc::dup2(nullfd, fd);
            libc::close(nullfd);
        }
    }
    backup
}

/// Restore a file descriptor previously saved by `silence_fd`.
pub(crate) fn restore_fd(fd: c_int, backup: c_int) {
    if backup >= 0 {
        // SAFETY: backup is a live descriptor returned by silence_fd.
        unsafe {
            libc::dup2(backup, fd);
            libc::close(backup);
        }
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

/// Clear and free the owned hot state.
///
/// # Safety
/// The caller must guarantee that no other thread can call into the loader
/// (including `hot_state`) while this function runs, and that no further API
/// calls can occur after it returns.  In this crate that is true only from
/// the library destructor.
pub(crate) unsafe fn free_hot_state() {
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
