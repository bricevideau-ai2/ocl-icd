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
    Param.new(name: sanitize_name(name, index), c_type: p, rust_type: "Option<#{fn_type}>", fn_ptr: true)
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

out = +"// @generated by rust/gen_rust.rb -- do not edit\n"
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
    out << "    pub clUnknown#{i}: Option<unsafe extern \"system\" fn() -> cl_int>,\n"
  end
end
out << "}\n\n"
out << "#[repr(C)]\npub struct _cl_disp_data {\n    pub dispatch: _cl_icd_dispatch,\n}\n\n"

# Helpers to call a typed dispatch entry.
out << "#[inline]\npub unsafe fn dispatch_call<T: Copy>(slot: &Option<T>) -> T {\n    slot.unwrap()\n}\n\n"

# Unsupported stubs.
ORDERED_APIS.each do |api|
  out << "pub unsafe extern \"system\" fn #{api.name}_unsupp(#{params_decl(api)})"
  out << " -> #{api.ret_rust}" unless api.ret_rust == '()'
  out << " {\n"
  errcode = api.params.find { |p| p.name == 'p_errcode_ret' }
  if errcode
    out << "    if !#{errcode.name}.is_null() { *#{errcode.name} = CL_INVALID_OPERATION; }\n"
    z = rust_zero(api.ret_rust)
    out << (z ? "    return #{z};\n" : "    return;\n")
  elsif NON_STANDARD_ERROR.include?(api.name)
    z = rust_zero(api.ret_rust)
    out << (z ? "    return #{z};\n" : "    return;\n")
  elsif api.name == 'clGetExtensionFunctionAddress'
    out << "    return std::ptr::null_mut();\n"
  elsif api.ret_rust == '()'
    out << "    return;\n"
  elsif api.ret_rust.start_with?('*') || HANDLE_TYPES.value?(api.ret_rust)
    out << "    return (CL_INVALID_OPERATION as isize) as #{api.ret_rust};\n"
  else
    out << "    return CL_INVALID_OPERATION;\n"
  end
  out << "}\n\n"
end

# Generic dispatch wrappers (_disp) for non-specific functions.
ORDERED_APIS.each do |api|
  next if SPECIFIC.include?(api.name)

  out << "pub unsafe extern \"system\" fn #{api.name}_disp(#{params_decl(api)})"
  out << " -> #{api.ret_rust}" unless api.ret_rust == '()'
  out << " {\n"
  first = api.params.first
  if first && first.c_type.strip == 'cl_platform_id'
    out << "    let #{first.name} = selectPlatformID(#{first.name});\n"
  end
  if first
    code = CL_DATA_TYPE_ERROR[first.c_type.strip]
    raise "no error code for #{first.c_type} in #{api.name}" unless code

    out << "    if #{first.name}.is_null() {\n"
    errcode = api.params.find { |p| p.name == 'p_errcode_ret' }
    if errcode
      out << "        if !#{errcode.name}.is_null() { *#{errcode.name} = #{code}; }\n"
      z = rust_zero(api.ret_rust)
      out << (z ? "        return #{z};\n" : "        return;\n")
    elsif NON_STANDARD_ERROR.include?(api.name)
      z = rust_zero(api.ret_rust)
      out << (z ? "        return #{z};\n" : "        return;\n")
    elsif api.ret_rust == '()'
      out << "        return;\n"
    elsif api.ret_rust.start_with?('*') || HANDLE_TYPES.value?(api.ret_rust)
      out << "        return (#{code} as isize) as #{api.ret_rust};\n"
    else
      out << "        return #{code};\n"
    end
    out << "    }\n"
    out << "    let dispatch = khr_icd2_dispatch(#{first.name} as *mut c_void);\n"
    call = "((*dispatch).#{api.name}.unwrap())(#{args_list(api)})"
    out << (api.ret_rust == '()' ? "    #{call};\n" : "    return #{call};\n")
  else
    # No first parameter: this should not happen for OpenCL entry points.
    out << "    return #{api.name}_unsupp(#{args_list(api)});\n"
  end
  out << "}\n\n"
end

# Exported generic entry points.
ORDERED_APIS.each do |api|
  next if SPECIFIC.include?(api.name)

  out << "#[no_mangle]\npub unsafe extern \"system\" fn #{api.name}(#{params_decl(api)})"
  out << " -> #{api.ret_rust}" unless api.ret_rust == '()'
  out << " {\n"
  out << "    debug_trace();\n"
  first = api.params.first
  out << "    _initClIcd_no_inline();\n" if first && first.c_type.strip == 'cl_platform_id'
  out << "    if !_first_layer.is_null() {\n"
  layer_call = "((*_first_layer).dispatch.#{api.name}.unwrap())(#{args_list(api)})"
  out << (api.ret_rust == '()' ? "        #{layer_call};\n        return;\n" : "        return #{layer_call};\n")
  out << "    }\n"
  if api.name == 'clGetExtensionFunctionAddressForPlatform'
    out << "    if p_func_name.is_null() { return std::ptr::null_mut(); }\n"
    out << "    if let Some(addr) = lookup_extension_function(p_func_name) { return addr; }\n"
    out << "    let p_platform = selectPlatformID(p_platform);\n"
    out << "    if p_platform.is_null() { return std::ptr::null_mut(); }\n"
    out << "    let dispatch = khr_icd2_dispatch(p_platform as *mut c_void);\n"
    out << "    return ((*dispatch).clGetExtensionFunctionAddressForPlatform.unwrap())(p_platform, p_func_name);\n"
  elsif first
    code = CL_DATA_TYPE_ERROR[first.c_type.strip]
    if first.c_type.strip == 'cl_platform_id'
      out << "    let #{first.name} = selectPlatformID(#{first.name});\n"
    end
    out << "    if #{first.name}.is_null() {\n"
    errcode = api.params.find { |p| p.name == 'p_errcode_ret' }
    if errcode
      out << "        if !#{errcode.name}.is_null() { *#{errcode.name} = #{code}; }\n"
      z = rust_zero(api.ret_rust)
      out << (z ? "        return #{z};\n" : "        return;\n")
    elsif NON_STANDARD_ERROR.include?(api.name)
      z = rust_zero(api.ret_rust)
      out << (z ? "        return #{z};\n" : "        return;\n")
    elsif api.ret_rust == '()'
      out << "        return;\n"
    elsif api.ret_rust.start_with?('*') || HANDLE_TYPES.value?(api.ret_rust)
      out << "        return (#{code} as isize) as #{api.ret_rust};\n"
    else
      out << "        return #{code};\n"
    end
    out << "    }\n"
    out << "    let dispatch = khr_icd2_dispatch(#{first.name} as *mut c_void);\n"
    call = "((*dispatch).#{api.name}.unwrap())(#{args_list(api)})"
    out << (api.ret_rust == '()' ? "    #{call};\n" : "    return #{call};\n")
  end
  out << "}\n\n"
end

# function_description table used by clGetExtensionFunctionAddress.
out << "#[repr(C)]\npub struct FuncDesc {\n    pub name: *const c_char,\n    pub addr: *mut c_void,\n}\n\n"
out << "unsafe impl Sync for FuncDesc {}\n\npub static function_description: [FuncDesc; #{ORDERED_APIS.length + 1}] = [\n"
ORDERED_APIS.each do |api|
  out << "    FuncDesc { name: b\"#{api.name}\\0\".as_ptr() as *const c_char, addr: #{api.name} as *mut c_void },\n"
end
out << "    FuncDesc { name: std::ptr::null(), addr: std::ptr::null_mut() },\n"
out << "];\n\n"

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
out << "pub unsafe fn _populate_dispatch_table(pid: cl_platform_id, pltfn: clIcdGetFunctionAddressForPlatformKHR_fn, dispatch: *mut _cl_icd_dispatch) {\n"
N_DISPATCH.times do |i|
  if KNOWN_ENTRIES[i]
    name = KNOWN_ENTRIES[i]
    out << "    let addr = pltfn(pid, b\"#{name}\\0\".as_ptr() as *const c_char);\n"
    out << "    (*dispatch).#{name} = fn_from_addr::<#{name}_fn>(addr);\n"
    out << "    if (*dispatch).#{name}.is_none() { (*dispatch).#{name} = Some(#{name}_unsupp); }\n"
  else
    out << "    (*dispatch).clUnknown#{i} = None;\n"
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


