/* Test ICD used to verify loader deinitialization/unloading order. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CL_TARGET_OPENCL_VERSION 310
#include <CL/opencl.h>
#include "ocl_icd_loader_gen.h"

#ifndef TEST_ICD_NAME
#define TEST_ICD_NAME "A"
#endif
#ifndef TEST_ICD_GPU
#define TEST_ICD_GPU 0
#endif

static struct _cl_platform_id test_platform;

static cl_int CL_API_CALL
testGetPlatformIDs(cl_uint num_entries, cl_platform_id *platforms, cl_uint *num_platforms)
{
  if (num_platforms) *num_platforms = 1;
  if (platforms && num_entries) platforms[0] = &test_platform;
  return CL_SUCCESS;
}

static cl_int CL_API_CALL
testGetPlatformInfo(cl_platform_id platform, cl_platform_info param_name,
                    size_t param_value_size, void *param_value,
                    size_t *param_value_size_ret)
{
  const char *str = NULL;
  cl_bool unloadable = CL_TRUE;
  size_t size = 0;
  (void)platform;
  switch (param_name) {
  case CL_PLATFORM_VENDOR:
    str = "unload order " TEST_ICD_NAME;
    break;
  case CL_PLATFORM_EXTENSIONS:
    str = "cl_khr_icd cl_khr_icd_unloadable";
    break;
  case CL_PLATFORM_ICD_SUFFIX_KHR:
    str = TEST_ICD_NAME;
    break;
  case CL_PLATFORM_UNLOADABLE_KHR:
    size = sizeof(unloadable);
    if (param_value) {
      if (param_value_size < size) return CL_INVALID_VALUE;
      memcpy(param_value, &unloadable, size);
    }
    if (param_value_size_ret) *param_value_size_ret = size;
    return CL_SUCCESS;
  default:
    return CL_INVALID_VALUE;
  }
  size = strlen(str) + 1;
  if (param_value) {
    if (param_value_size < size) return CL_INVALID_VALUE;
    memcpy(param_value, str, size);
  }
  if (param_value_size_ret) *param_value_size_ret = size;
  return CL_SUCCESS;
}

static cl_int CL_API_CALL
testGetDeviceIDs(cl_platform_id platform, cl_device_type device_type,
                 cl_uint num_entries, cl_device_id *devices,
                 cl_uint *num_devices)
{
  (void)platform; (void)num_entries; (void)devices;
  if (!num_devices) return CL_SUCCESS;
  switch (device_type) {
  case CL_DEVICE_TYPE_GPU: *num_devices = TEST_ICD_GPU; break;
  case CL_DEVICE_TYPE_CPU: *num_devices = 0; break;
  case CL_DEVICE_TYPE_ALL: *num_devices = TEST_ICD_GPU; break;
  default: *num_devices = 0; break;
  }
  return CL_SUCCESS;
}

static void * CL_API_CALL
testGetExtensionFunctionAddress(const char *name)
{
  if (!strcmp(name, "clIcdGetPlatformIDsKHR")) return (void *)testGetPlatformIDs;
  if (!strcmp(name, "clGetPlatformInfo")) return (void *)testGetPlatformInfo;
  if (!strcmp(name, "clGetDeviceIDs")) return (void *)testGetDeviceIDs;
  return NULL;
}

static void log_event(const char *event)
{
  const char *path = getenv("OCL_ICD_UNLOAD_ORDER_LOG");
  FILE *f;
  if (!path) return;
  f = fopen(path, "a");
  if (!f) return;
  fprintf(f, "%s %s\n", event, TEST_ICD_NAME);
  fclose(f);
}

__attribute__((constructor)) static void on_load(void) { log_event("load"); }
__attribute__((destructor)) static void on_unload(void) { log_event("unload"); }

CL_API_ENTRY cl_int CL_API_CALL
clIcdGetPlatformIDsKHR(cl_uint num_entries, cl_platform_id *platforms,
                       cl_uint *num_platforms)
{
  return testGetPlatformIDs(num_entries, platforms, num_platforms);
}

CL_API_ENTRY cl_int CL_API_CALL
clGetPlatformInfo(cl_platform_id platform, cl_platform_info param_name,
                  size_t param_value_size, void *param_value,
                  size_t *param_value_size_ret)
{
  return testGetPlatformInfo(platform, param_name, param_value_size,
                            param_value, param_value_size_ret);
}

CL_API_ENTRY cl_int CL_API_CALL
clGetDeviceIDs(cl_platform_id platform, cl_device_type device_type,
               cl_uint num_entries, cl_device_id *devices,
               cl_uint *num_devices)
{
  return testGetDeviceIDs(platform, device_type, num_entries, devices,
                         num_devices);
}

CL_API_ENTRY void * CL_API_CALL
clGetExtensionFunctionAddress(const char *name)
{
  return testGetExtensionFunctionAddress(name);
}

static struct _cl_icd_dispatch test_dispatch = {
  .clGetPlatformIDs = (cl_int (CL_API_CALL *)(cl_uint, cl_platform_id *, cl_uint *))testGetPlatformIDs,
  .clGetPlatformInfo = (cl_int (CL_API_CALL *)(cl_platform_id, cl_platform_info, size_t, void *, size_t *))testGetPlatformInfo,
  .clGetDeviceIDs = (cl_int (CL_API_CALL *)(cl_platform_id, cl_device_type, cl_uint, cl_device_id *, cl_uint *))testGetDeviceIDs,
  .clGetExtensionFunctionAddress = (void *(CL_API_CALL *)(const char *))testGetExtensionFunctionAddress,
};

__attribute__((constructor)) static void init_platform(void)
{
  test_platform.dispatch = &test_dispatch;
}
