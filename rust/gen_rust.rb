#!/usr/bin/env ruby
# frozen_string_literal: true
#
# Generate the Rust FFI bindings and typed dispatch tables for the ocl-icd
# loader from ocl_interface.yaml.  This intentionally reuses the database
# loader from the existing icd_generator.rb so that the C and Rust loaders
# always agree on the OpenCL entry points and their dispatch-table indices.

require 'optparse'
require 'set'

options = {
  database: nil,
  headers: nil,
  output: nil,
  config_output: nil,
  exports_output: nil
}
OptionParser.new do |opts|
  opts.banner = 'Usage: gen_rust.rb --database ocl_interface.yaml --output generated.rs'
  opts.on('-d', '--database FILE', String) { |v| options[:database] = v }
  opts.on('-H', '--headers DIR', String, 'directory containing CL/*.h (default: bundled khronos-headers)') { |v| options[:headers] = v }
  opts.on('-o', '--output FILE', String) { |v| options[:output] = v }
  opts.on('-c', '--config FILE', String, 'write Rust configuration constants') { |v| options[:config_output] = v }
  opts.on('-e', '--exports FILE', String, 'write the list of public OpenCL symbols') { |v| options[:exports_output] = v }
end.parse!

root = File.expand_path('..', __dir__)
options[:database] ||= File.join(root, 'ocl_interface.yaml')
options[:headers] ||= File.join(root, 'khronos-headers', 'CL')
options[:output] ||= File.join(root, 'rust', 'src', 'generated.rs')

require File.join(root, 'icd_generator.rb')
IcdGenerator.load_database(options[:database], false)

API_ENTRIES = $api_entries
KNOWN_ENTRIES = $known_entries
KEY_ENTRIES = $key_entries
VERSIONS = $versions_entries
N_DISPATCH = API_ENTRIES.length + $buff
LAST_FUNCTION = KNOWN_ENTRIES.keys.max
WINDOWS_FUNCS = $windows_funcs

# Types for which we provide hand-written Rust definitions.
HANDLE_TYPES = {
  'cl_platform_id' => 'cl_platform_id',
  'cl_device_id' => 'cl_device_id',
  'cl_context' => 'cl_context',
  'cl_command_queue' => 'cl_command_queue',
  'cl_mem' => 'cl_mem',
  'cl_program' => 'cl_program',
  'cl_kernel' => 'cl_kernel',
  'cl_event' => 'cl_event',
  'cl_sampler' => 'cl_sampler'
}.freeze
STRUCT_TYPES = %w[cl_image_format cl_image_desc cl_name_version cl_name_version_khr].freeze

PRIMITIVES = {
  'void' => 'c_void',
  'char' => 'c_char',
  'signed char' => 'i8',
  'unsigned char' => 'u8',
  'short' => 'i16',
  'short int' => 'i16',
  'signed short' => 'i16',
  'signed short int' => 'i16',
  'unsigned short' => 'u16',
  'unsigned short int' => 'u16',
  'int' => 'c_int',
  'signed' => 'c_int',
  'signed int' => 'c_int',
  'unsigned' => 'c_uint',
  'unsigned int' => 'c_uint',
  'long' => 'c_long',
  'long int' => 'c_long',
  'signed long' => 'c_long',
  'signed long int' => 'c_long',
  'unsigned long' => 'c_ulong',
  'unsigned long int' => 'c_ulong',
  'long long' => 'i64',
  'long long int' => 'i64',
  'signed long long' => 'i64',
  'unsigned long long' => 'u64',
  'unsigned long long int' => 'u64',
  'float' => 'f32',
  'double' => 'f64',
  'size_t' => 'usize',
  'ssize_t' => 'isize',
  'intptr_t' => 'isize',
  'uintptr_t' => 'usize',
  'ptrdiff_t' => 'isize',
  'int8_t' => 'i8',
  'uint8_t' => 'u8',
  'int16_t' => 'i16',
  'uint16_t' => 'u16',
  'int32_t' => 'i32',
  'uint32_t' => 'u32',
  'int64_t' => 'i64',
  'uint64_t' => 'u64',
  '__int8' => 'i8',
  '__int16' => 'i16',
  '__int32' => 'i32',
  '__int64' => 'i64',
  'unsigned __int8' => 'u8',
  'unsigned __int16' => 'u16',
  'unsigned __int32' => 'u32',
  'unsigned __int64' => 'u64',
  'UINT' => 'c_uint',
  'INT' => 'c_int'
}.freeze

# Parse simple typedefs from the Khronos headers.  This is not a complete C
# parser; it only needs to resolve the scalar/pointer typedefs used in the
# OpenCL API declarations.
def parse_typedefs(dir)
  map = {}
  %w[cl_platform.h cl.h cl_gl.h cl_egl.h cl_ext.h].each do |file|
    path = File.join(dir, file)
    next unless File.file?(path)

    text = File.read(path)
    text = text.gsub(%r{/\*.*?\*/}m, '').gsub(%r{//.*$}, '')
    text.scan(/typedef\s+([^;{}]+?)\s+([A-Za-z_]\w*)\s*;/) do |under, name|
      map[name] = under.strip
    end
  end
  map
end

TYPEDEFS = parse_typedefs(options[:headers])

CALLBACK_ALIASES = {
  'unsafe extern "system" fn(*const c_char, *const c_void, usize, *mut c_void)' => 'ffi::ContextNotifyFn',
  'unsafe extern "system" fn(cl_program, *mut c_void)' => 'ffi::ProgramNotifyFn',
  'unsafe extern "system" fn(*mut c_void)' => 'ffi::NativeKernelFn',
  'unsafe extern "system" fn(cl_event, i32, *mut c_void)' => 'ffi::EventNotifyFn',
  'unsafe extern "system" fn(cl_mem, *mut c_void)' => 'ffi::MemObjectNotifyFn',
  'unsafe extern "system" fn(cl_command_queue, u32, *mut *mut c_void, *mut c_void)' => 'ffi::SVMFreeFn',
  'unsafe extern "system" fn(cl_context, *mut c_void)' => 'ffi::ContextDestructorFn'
}.freeze

Param = Struct.new(:name, :c_type, :rust_type, :fn_ptr, keyword_init: true)
Api = Struct.new(:key, :name, :ret_c, :ret_rust, :params, :entry, keyword_init: true)

def sanitize_name(name, index)
  n = name.to_s.strip
  n = n.sub(/\[[^\]]*\]\s*\z/, '').strip
  n = "arg#{index}" if n.empty?
  n = "arg#{index}" unless n =~ /\A[A-Za-z_]\w*\z/
  "p_#{n}"
end

def split_top_level(str)
  result = []
  depth = 0
  current = +''
  str.each_char do |ch|
    case ch
    when '('
      depth += 1
      current << ch
    when ')'
      depth -= 1
      current << ch
    when ','
      if depth.zero?
        result << current.strip
        current = +''
      else
        current << ch
      end
    else
      current << ch
    end
  end
  result << current.strip unless current.strip.empty?
  result
end

def resolve_underlying(under, seen = Set.new)
  u = under.to_s.strip.gsub(/\s+/, ' ')
  u = u.sub(/\Aconst\s+/, '').sub(/\Avolatile\s+/, '')
  return PRIMITIVES[u] if PRIMITIVES.key?(u)
  return HANDLE_TYPES[u] if HANDLE_TYPES.key?(u)
  return u if STRUCT_TYPES.include?(u)
  if TYPEDEFS.key?(u)
    raise "typedef loop at #{u}" if seen.include?(u)

    return resolve_underlying(TYPEDEFS[u], seen + [u])
  end
  # Pointer typedef (e.g. "struct __GLsync *" or "void *").
  if u =~ /\A(.*?)(?:\s*\*+)\s*\z/
    base = Regexp.last_match(1).strip
    stars = u[base.length..].count('*')
    base = base.sub(/\Astruct\s+\w+/, 'void').sub(/\Aunion\s+\w+/, 'void')
    base = base.sub(/\Aenum\s+\w+/, 'int')
    inner = resolve_underlying(base, seen)
    result = inner
    stars.times { result = "*mut #{result}" }
    return result
  end
  if u =~ /\Astruct\s+\w+\z/ || u =~ /\Aunion\s+\w+\z/
    return 'c_void'
  end
  return 'c_int' if u =~ /\Aenum\s+\w+\z/

  raise "unknown C type '#{under}'"
end

def base_type_to_rust(base)
  b = base.to_s.strip.gsub(/\s+/, ' ')
  b = b.sub(/\Aconst\s+/, '').sub(/\Avolatile\s+/, '')
  return 'usize' if b == 'size_t'
  return 'c_void' if b == 'void'

  resolve_underlying(b)
end

def c_type_to_rust(c_type)
  t = c_type.to_s.strip.gsub(/\s+/, ' ')
  t = t.gsub(/\bCL_CALLBACK\b/, '').strip
  # An array suffix in a type is a pointer to its element type.
  t = t.sub(/\[\s*\]\s*\z/, '').strip + ' *' if t =~ /\[\s*\]\s*\z/
  stars = 0
  while t.end_with?('*')
    stars += 1
    t = t[0...-1].rstrip
  end
  base_const = false
  if t =~ /\Aconst\s+/
    base_const = true
    t = t.sub(/\Aconst\s+/, '')
  end
  t = t.sub(/\Avolatile\s+/, '')
  base = base_type_to_rust(t)
  result = base
  stars.times do |i|
    result = i.zero? && base_const ? "*const #{result}" : "*mut #{result}"
  end
  result
end

def parse_param(raw, index)
  p = raw.strip
  return nil if p.empty? || p == 'void'

  if p =~ /\A(.*?)\(\s*(?:CL_CALLBACK\s*)?\*\s*([A-Za-z_]\w*)?\s*\)\s*\((.*)\)\s*\z/m
    ret_c = Regexp.last_match(1).strip
    name = Regexp.last_match(2)
    inner = Regexp.last_match(3)
    inner_params = split_top_level(inner).each_with_index.map { |ip, i| parse_param(ip, i) }.compact
    ret_rust = ret_c == 'void' ? '()' : c_type_to_rust(ret_c)
    inner_types = inner_params.map(&:rust_type)
    fn_type = +"unsafe extern \"system\" fn(#{inner_types.join(', ')})"
    fn_type << " -> #{ret_rust}" unless ret_rust == '()'
    callback_type = CALLBACK_ALIASES.fetch(fn_type, fn_type)
    Param.new(name: sanitize_name(name, index), c_type: p, rust_type: "Option<#{callback_type}>", fn_ptr: true)
  else
    name = nil
    type_part = p
    if p =~ /([A-Za-z_]\w*)\s*((?:\[[^\]]*\]\s*)+)\z/
      name = Regexp.last_match(1)
      type_part = p.sub(/\s*[A-Za-z_]\w*\s*(?:\[[^\]]*\]\s*)+\z/, '').strip
      type_part = "#{type_part} *" unless type_part.end_with?(']', '*')
    elsif p =~ /\A(.*?)([A-Za-z_]\w*)\s*\z/m
      prefix = Regexp.last_match(1)
      candidate = Regexp.last_match(2)
      if prefix.strip.empty?
        type_part = p
      else
        type_part = prefix.strip
        name = candidate
      end
    end
    Param.new(name: sanitize_name(name, index), c_type: type_part, rust_type: c_type_to_rust(type_part), fn_ptr: false)
  end
end

def parse_api(key, entry)
  clean = entry.sub(/(.*\)).*/m) { $1 }.gsub('/*', '').gsub('*/', '').gsub("\r", '')
  m = clean.match(/CL_API_ENTRY\s+(.*?)\s+CL_API_CALL\s*([A-Za-z_]\w*)\s*\((.*)\)/m)
  raise "cannot parse API entry #{key}: #{entry}" unless m

  ret_c = m[1].strip
  name = m[2]
  params = split_top_level(m[3]).each_with_index.map { |p, i| parse_param(p, i) }.compact
  ret_rust = ret_c == 'void' ? '()' : c_type_to_rust(ret_c)
  Api.new(key: key, name: name, ret_c: ret_c, ret_rust: ret_rust, params: params, entry: entry)
end

APIS_BY_KEY = {}
KNOWN_ENTRIES.each do |key, name|
  APIS_BY_KEY[key.to_i] = parse_api(key.to_i, API_ENTRIES[name])
end
ORDERED_APIS = APIS_BY_KEY.keys.sort.map { |k| APIS_BY_KEY[k] }

SPECIFIC = $specific_loader_funcs
NON_STANDARD_ERROR = $non_standard_error
CL_DATA_TYPE_ERROR = $cl_data_type_error

def rust_zero(ret)
  return nil if ret == '()'
  return 'std::ptr::null_mut()' if ret.start_with?('*') || HANDLE_TYPES.value?(ret)

  '0'
end

def rust_invalid_return(ret, code)
  return nil if ret == '()'
  return "(#{code} as isize) as #{ret}" if ret.start_with?('*') || HANDLE_TYPES.value?(ret)

  code
end

def fn_type_for(api)
  params = api.params.map(&:rust_type)
  s = +"unsafe extern \"system\" fn(#{params.join(', ')})"
  s << " -> #{api.ret_rust}" unless api.ret_rust == '()'
  s
end

def params_decl(api)
  api.params.map { |p| "#{p.name}: #{p.rust_type}" }.join(', ')
end

def args_list(api)
  api.params.map(&:name).join(', ')
end

def fn_ptr_cast(api, expr)
  "std::mem::transmute_copy::<*mut c_void, Option<#{fn_type_for(api)}>>(&#{expr})"
end

def safety_comment(out, indent, text)
  out << "#{indent}// SAFETY: #{text}\n"
end

def emit_ffi_fn(out, name, params, ret, body, exported: false)
  out << "// SAFETY: C ABI entry point for #{name}; the caller upholds the OpenCL argument contract.\n"
  out << "#[no_mangle]\n" if exported
  out << "pub unsafe extern \"system\" fn #{name}(#{params}) -> #{ret} {\n"
  out << body
  out << "}\n\n"
end

def emit_errcode_write(out, indent, var, code, api_name)
  safety_comment(out, indent, "#{var} is null or a valid cl_int pointer supplied by the #{api_name} caller; the non-null branch is taken.")
  out << "#{indent}unsafe { *#{var} = #{code}; }\n"
end

def emit_layer_call(out, indent, api, args, ret)
  safety_comment(out, indent, "f is the #{api.name} entry point from the active layer chain; the loader keeps that layer library loaded while it is linked.")
  call = "unsafe { f(#{args}) }"
  out << (ret == '()' ? "#{indent}#{call};\n" : "#{indent}return #{call};\n")
end

def emit_body_call(out, indent, api, target, args, ret)
  safety_comment(out, indent, "the caller upholds the #{api.name} argument contract, so the handles and arrays passed to #{target} are valid.")
  call = "unsafe { #{target}(#{args}) }"
  out << (ret == '()' ? "#{indent}#{call};\n" : "#{indent}return #{call};\n")
end

def emit_dispatch_for(out, indent, first_name, api_name)
  safety_comment(out, indent, "#{first_name} is a valid OpenCL object supplied by the #{api_name} caller and its vendor library remains loaded.")
  out << "#{indent}let dispatch = unsafe { ffi::dispatch_for_object_raw(#{first_name} as *mut c_void) };\n"
end

def emit_dispatch_call(out, indent, api, first_name, args, ret)
  safety_comment(out, indent, "dispatch was obtained from #{first_name}, a valid OpenCL object supplied by the #{api.name} caller; its vendor library is loaded and the #{api.name} entry is non-null.")
  call = "unsafe { (*dispatch).#{api.name}.unwrap()(#{args}) }"
  out << (ret == '()' ? "#{indent}#{call};\n" : "#{indent}return #{call};\n")
end

out = +"// @generated by rust/gen_rust.rb -- do not edit\n"
out << "use crate::*;\nuse crate::ffi;\nuse crate::loader;\n\n"
out << "pub const OCL_ICD_DISPATCH_ENTRIES: usize = #{N_DISPATCH};\n"
out << "pub const OCL_ICD_LAST_FUNCTION: usize = #{LAST_FUNCTION};\n\n"

# Function pointer typedefs.
ORDERED_APIS.each do |api|
  out << "pub type #{api.name}_fn = #{fn_type_for(api)};\n"
end
out << "\n"

# Dispatch table.
out << "#[repr(C)]\n#[derive(Copy, Clone)]\npub struct _cl_icd_dispatch {\n"
N_DISPATCH.times do |i|
  if KNOWN_ENTRIES[i]
    out << "    pub #{KNOWN_ENTRIES[i]}: Option<#{KNOWN_ENTRIES[i]}_fn>,\n"
  else
    out << "    pub clUnknown#{i}: Option<ffi::UnknownDispatchFn>,\n"
  end
end
out << "}\n\n"
out << "impl _cl_icd_dispatch {\n"
out << "    pub fn zeroed() -> Self {\n        Self {\n"
N_DISPATCH.times do |i|
  field = KNOWN_ENTRIES[i] || "clUnknown#{i}"
  out << "            #{field}: None,\n"
end
out << "        }\n    }\n\n"
out << "    pub fn overlay_entries(&mut self, layer: &Self, limit: usize) {\n"
N_DISPATCH.times do |i|
  field = KNOWN_ENTRIES[i] || "clUnknown#{i}"
  out << "        if limit > #{i} { self.#{field} = layer.#{field}.or(self.#{field}); }\n"
end
out << "    }\n}\n\n"
out << "#[repr(C)]\npub struct _cl_disp_data {\n    pub dispatch: _cl_icd_dispatch,\n}\n\n"

# Unsupported stubs.
ORDERED_APIS.each do |api|
  body = +''
  errcode = api.params.find { |p| p.name == 'p_errcode_ret' }
  if errcode
    body << "    if !#{errcode.name}.is_null() {\n"
    emit_errcode_write(body, '        ', errcode.name, 'CL_INVALID_OPERATION', api.name)
    body << "    }\n"
    z = rust_zero(api.ret_rust)
    body << (z ? "    return #{z};\n" : "    return;\n")
  elsif NON_STANDARD_ERROR.include?(api.name)
    z = rust_zero(api.ret_rust)
    body << (z ? "    return #{z};\n" : "    return;\n")
  elsif api.name == 'clGetExtensionFunctionAddress'
    body << "    return std::ptr::null_mut();\n"
  elsif api.ret_rust == '()'
    body << "    return;\n"
  elsif api.ret_rust.start_with?('*') || HANDLE_TYPES.value?(api.ret_rust)
    body << "    return (CL_INVALID_OPERATION as isize) as #{api.ret_rust};\n"
  else
    body << "    return CL_INVALID_OPERATION;\n"
  end
  emit_ffi_fn(out, "#{api.name}_unsupp", params_decl(api), api.ret_rust, body)
end

# Generic dispatch wrappers (_disp) for non-specific functions.
ORDERED_APIS.each do |api|
  next if SPECIFIC.include?(api.name)

  body = +''
  first = api.params.first
  if first && first.c_type.strip == 'cl_platform_id'
    body << "    let #{first.name} = loader::select_platform_raw(#{first.name});\n"
  end
  if first
    code = CL_DATA_TYPE_ERROR[first.c_type.strip]
    raise "no error code for #{first.c_type} in #{api.name}" unless code

    body << "    if #{first.name}.is_null() {\n"
    errcode = api.params.find { |p| p.name == 'p_errcode_ret' }
    if errcode
      emit_errcode_write(body, '        ', errcode.name, code, api.name)
      z = rust_zero(api.ret_rust)
      body << (z ? "        return #{z};\n" : "        return;\n")
    elsif NON_STANDARD_ERROR.include?(api.name)
      z = rust_zero(api.ret_rust)
      body << (z ? "        return #{z};\n" : "        return;\n")
    elsif api.ret_rust == '()'
      body << "        return;\n"
    elsif api.ret_rust.start_with?('*') || HANDLE_TYPES.value?(api.ret_rust)
      body << "        return (#{code} as isize) as #{api.ret_rust};\n"
    else
      body << "        return #{code};\n"
    end
    body << "    }\n"
    emit_dispatch_for(body, '    ', first.name, api.name)
    emit_dispatch_call(body, '    ', api, first.name, args_list(api), api.ret_rust)
  else
    body << "    // SAFETY: #{api.name}_unsupp is the loader's stub for #{api.name}; the caller upholds the argument contract.\n"
    body << "    return unsafe { #{api.name}_unsupp(#{args_list(api)}) };\n"
  end
  emit_ffi_fn(out, "#{api.name}_disp", params_decl(api), api.ret_rust, body)
end

# Specific dispatch wrappers (_disp).
SPECIFIC_BODY = {
  'clGetExtensionFunctionAddress' => 'ffi::clGetExtensionFunctionAddress_body',
  'clGetPlatformIDs' => 'ffi::clGetPlatformIDs_body',
  'clCreateContext' => 'ffi::clCreateContext_body',
  'clCreateContextFromType' => 'ffi::clCreateContextFromType_body',
  'clGetGLContextInfoKHR' => 'ffi::clGetGLContextInfoKHR_body',
  'clWaitForEvents' => 'ffi::clWaitForEvents_body',
  'clUnloadCompiler' => 'loader::clUnloadCompiler_body'
}.freeze
INIT_SPECIFIC = %w[
  clGetExtensionFunctionAddress clGetPlatformIDs clCreateContext
  clCreateContextFromType clGetGLContextInfoKHR
].freeze

SPECIFIC.each do |name|
  api = APIS_BY_KEY.values.find { |a| a.name == name }
  next unless api

  body = +''
  target = SPECIFIC_BODY.fetch(name)
  if name == 'clUnloadCompiler'
    body << "    #{target}()\n"
  else
    emit_body_call(body, '    ', api, target, args_list(api), api.ret_rust)
  end
  emit_ffi_fn(out, "#{name}_disp", params_decl(api), api.ret_rust, body)
end

# Exported generic entry points.
ORDERED_APIS.each do |api|
  next if SPECIFIC.include?(api.name)

  body = +''
  body << "    debug_trace();\n"
  first = api.params.first
  body << "    loader::_initClIcd_no_inline();\n" if first && first.c_type.strip == 'cl_platform_id'
  body << "    if let Some(f) = loader::first_layer_fn(|d| d.#{api.name}) {\n"
  emit_layer_call(body, '        ', api, args_list(api), api.ret_rust)
  body << "        return;\n" if api.ret_rust == '()'
  body << "    }\n"
  if api.name == 'clGetExtensionFunctionAddressForPlatform'
    body << "    if p_func_name.is_null() { return std::ptr::null_mut(); }\n"
    body << "    // SAFETY: p_func_name was checked non-null and the caller supplies a NUL-terminated string.\n"
    body << "    let name = unsafe { ::std::ffi::CStr::from_ptr(p_func_name) }.to_bytes();\n"
    body << "    if let Some(addr) = ffi::lookup_extension_function(name) { return addr; }\n"
    body << "    let p_platform = loader::select_platform_raw(p_platform);\n"
    body << "    if p_platform.is_null() { return std::ptr::null_mut(); }\n"
    emit_dispatch_for(body, '    ', 'p_platform', api.name)
    body << "    // SAFETY: dispatch was obtained from p_platform, a valid platform selected by the loader; its vendor library is loaded and clGetExtensionFunctionAddressForPlatform is non-null.\n"
    body << "    return unsafe { (*dispatch).clGetExtensionFunctionAddressForPlatform.unwrap()(p_platform, p_func_name) };\n"
  elsif first
    code = CL_DATA_TYPE_ERROR[first.c_type.strip]
    if first.c_type.strip == 'cl_platform_id'
      body << "    let #{first.name} = loader::select_platform_raw(#{first.name});\n"
    end
    body << "    if #{first.name}.is_null() {\n"
    errcode = api.params.find { |p| p.name == 'p_errcode_ret' }
    if errcode
      emit_errcode_write(body, '        ', errcode.name, code, api.name)
      z = rust_zero(api.ret_rust)
      body << (z ? "        return #{z};\n" : "        return;\n")
    elsif NON_STANDARD_ERROR.include?(api.name)
      z = rust_zero(api.ret_rust)
      body << (z ? "        return #{z};\n" : "        return;\n")
    elsif api.ret_rust == '()'
      body << "        return;\n"
    elsif api.ret_rust.start_with?('*') || HANDLE_TYPES.value?(api.ret_rust)
      body << "        return (#{code} as isize) as #{api.ret_rust};\n"
    else
      body << "        return #{code};\n"
    end
    body << "    }\n"
    emit_dispatch_for(body, '    ', first.name, api.name)
    emit_dispatch_call(body, '    ', api, first.name, args_list(api), api.ret_rust)
  end
  emit_ffi_fn(out, api.name, params_decl(api), api.ret_rust, body, exported: true)
end

# Exported specific entry points.
SPECIFIC.each do |name|
  api = APIS_BY_KEY.values.find { |a| a.name == name }
  next unless api

  body = +''
  body << "    debug_trace();\n"
  body << "    loader::_initClIcd_no_inline();\n" if INIT_SPECIFIC.include?(name)
  body << "    if let Some(f) = loader::first_layer_fn(|d| d.#{name}) {\n"
  emit_layer_call(body, '        ', api, args_list(api), api.ret_rust)
  body << "        return;\n" if api.ret_rust == '()'
  body << "    }\n"
  target = SPECIFIC_BODY.fetch(name)
  if name == 'clUnloadCompiler'
    body << "    #{target}()\n"
  else
    emit_body_call(body, '    ', api, target, args_list(api), api.ret_rust)
  end
  emit_ffi_fn(out, name, params_decl(api), api.ret_rust, body, exported: true)
end

# function_description table used by clGetExtensionFunctionAddress.
out << "pub struct FuncDesc {\n    pub name: &'static [u8],\n    pub addr: usize,\n}\n\n"
out << "pub fn function_description() -> &'static [FuncDesc] {\n"
out << "    static TABLE: std::sync::OnceLock<Vec<FuncDesc>> = std::sync::OnceLock::new();\n"
out << "    TABLE.get_or_init(|| vec![\n"
ORDERED_APIS.each do |api|
  out << "        FuncDesc { name: b\"#{api.name}\", addr: #{api.name} as usize },\n"
end
out << "        FuncDesc { name: b\"\", addr: 0 },\n"
out << "    ])\n"
out << "}\n\n"

# Dispatch tables.
emit_table = lambda do |table_name, suffix|
  out << "pub static #{table_name}: _cl_icd_dispatch = _cl_icd_dispatch {\n"
  N_DISPATCH.times do |i|
    if KNOWN_ENTRIES[i]
      out << "    #{KNOWN_ENTRIES[i]}: Some(#{KNOWN_ENTRIES[i]}_#{suffix}),\n"
    else
      out << "    clUnknown#{i}: None,\n"
    end
  end
  out << "};\n\n"
end
emit_table.call('master_dispatch', 'disp')
emit_table.call('deinit_dispatch', 'unsupp')

# Populate a loader-managed dispatch table for cl_khr_icd2 platforms.
out << "/// Fill a loader-managed dispatch table for a cl_khr_icd2 platform.\n"
out << "///\n"
out << "/// # Safety\n"
out << "/// `pltfn` must be the vendor's clIcdGetFunctionAddressForPlatformKHR entry\n"
out << "/// point and `pid` must be a platform handle returned by that vendor.\n"
out << "pub(crate) unsafe fn _populate_dispatch_table(\n"
out << "    pid: ffi::PlatformPtr,\n"
out << "    pltfn: clIcdGetFunctionAddressForPlatformKHR_fn,\n"
out << "    dispatch: &mut _cl_icd_dispatch,\n"
out << ") {\n"
N_DISPATCH.times do |i|
  if KNOWN_ENTRIES[i]
    name = KNOWN_ENTRIES[i]
    out << "    // SAFETY: pltfn is the vendor's clIcdGetFunctionAddressForPlatformKHR entry point, pid is a valid platform handle, and the name is NUL-terminated.\n"
    out << "    let addr = unsafe { pltfn(pid.as_raw(), b\"#{name}\\0\".as_ptr() as *const c_char) };\n"
    out << "    // SAFETY: addr is null or the vendor's #{name} entry point, whose declared signature is #{name}_fn.\n"
    out << "    dispatch.#{name} = unsafe { ffi::fn_from_addr::<#{name}_fn>(addr) };\n"
    out << "    if dispatch.#{name}.is_none() { dispatch.#{name} = Some(#{name}_unsupp); }\n"
  else
    out << "    dispatch.clUnknown#{i} = None;\n"
  end
end
out << "}\n\n"

File.write(options[:output], out)

if options[:exports_output]
  File.open(options[:exports_output], 'w') do |f|
    ORDERED_APIS.each { |api| f.puts(api.name) }
  end
end

if options[:config_output]
  vendor = ENV['OCL_ICD_VENDORDIR'] || '/etc/OpenCL/vendors'
  layer = ENV['OCL_ICD_LAYERDIR'] || '/etc/OpenCL/layers'
  version = ENV['OCL_ICD_VERSION'] || '2.3.5'
  name = ENV['OCL_ICD_NAME'] || 'OpenCL ICD Loader'
  opencl = ENV['OCL_ICD_OPENCL_VERSION'] || '3.1'
  debug = ENV['OCL_ICD_DEBUG'] || '1'
  esc = ->(s) { s.gsub('\\', '\\\\').gsub('"', '\\"') }
  File.open(options[:config_output], 'w') do |f|
    f.puts '// @generated by rust/gen_rust.rb -- do not edit'
    f.puts "pub const ETC_OPENCL_VENDORS: &[u8] = b\"#{esc.call(vendor)}\\0\";"
    f.puts "pub const ETC_OPENCL_LAYERS: &[u8] = b\"#{esc.call(layer)}\\0\";"
    f.puts "pub const PACKAGE_VERSION: &[u8] = b\"#{esc.call(version)}\\0\";"
    f.puts "pub const PACKAGE_NAME: &[u8] = b\"#{esc.call(name)}\\0\";"
    f.puts "pub const OCL_ICD_OPENCL_VERSION: &[u8] = b\"#{esc.call(opencl)}\\0\";"
    f.puts "pub const OCL_ICD_OPENCL_VERSION_STRING: &[u8] = b\"OpenCL #{esc.call(opencl)}\\0\";"
    f.puts "pub const DEBUG_ENABLED: bool = #{debug == '1' ? 'true' : 'false'};"
  end
end

puts "generated #{options[:output]} (#{ORDERED_APIS.length} entry points, #{N_DISPATCH} dispatch slots)"
File.write(options[:output], out)

if options[:exports_output]
  File.open(options[:exports_output], 'w') do |f|
    ORDERED_APIS.each { |api| f.puts(api.name) }
  end
end

if options[:config_output]
  vendor = ENV['OCL_ICD_VENDORDIR'] || '/etc/OpenCL/vendors'
  layer = ENV['OCL_ICD_LAYERDIR'] || '/etc/OpenCL/layers'
  version = ENV['OCL_ICD_VERSION'] || '2.3.5'
  name = ENV['OCL_ICD_NAME'] || 'OpenCL ICD Loader'
  opencl = ENV['OCL_ICD_OPENCL_VERSION'] || '3.1'
  debug = ENV['OCL_ICD_DEBUG'] || '1'
  esc = ->(s) { s.gsub('\\', '\\\\').gsub('"', '\\"') }
  File.open(options[:config_output], 'w') do |f|
    f.puts '// @generated by rust/gen_rust.rb -- do not edit'
    f.puts "pub const ETC_OPENCL_VENDORS: &[u8] = b\"#{esc.call(vendor)}\\0\";"
    f.puts "pub const ETC_OPENCL_LAYERS: &[u8] = b\"#{esc.call(layer)}\\0\";"
    f.puts "pub const PACKAGE_VERSION: &[u8] = b\"#{esc.call(version)}\\0\";"
    f.puts "pub const PACKAGE_NAME: &[u8] = b\"#{esc.call(name)}\\0\";"
    f.puts "pub const OCL_ICD_OPENCL_VERSION: &[u8] = b\"#{esc.call(opencl)}\\0\";"
    f.puts "pub const OCL_ICD_OPENCL_VERSION_STRING: &[u8] = b\"OpenCL #{esc.call(opencl)}\\0\";"
    f.puts "pub const DEBUG_ENABLED: bool = #{debug == '1' ? 'true' : 'false'};"
  end
end

puts "generated #{options[:output]} (#{ORDERED_APIS.length} entry points, #{N_DISPATCH} dispatch slots)"
