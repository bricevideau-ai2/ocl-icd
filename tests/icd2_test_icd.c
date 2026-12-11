/* Minimal cl_khr_icd2 (loader-managed dispatch) test ICD. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#define CL_TARGET_OPENCL_VERSION 310
#include <CL/opencl.h>
#include "ocl_icd_loader_gen.h"

#if INTPTR_MAX == INT32_MAX
#define TEST_ICD2_TAG ((intptr_t)0x434C3331)
#else
#define TEST_ICD2_TAG ((intptr_t)0x4F50454E434C3331)
#endif

struct test_platform {
  struct _cl_icd_dispatch *dispatch;
  void *disp_data;
};

static struct _cl_icd_dispatch icd2_tag_dispatch;
static struct test_platform test_platform = { &icd2_tag_dispatch, NULL };

static cl_int CL_API_CALL
testGetPlatformIDs(cl_uint n, cl_platform_id *platforms, cl_uint *num)
{
  if (num) *num = 1;
  if (platforms && n) platforms[0] = (cl_platform_id)&test_platform;
  return CL_SUCCESS;
}

static cl_int CL_API_CALL
testGetPlatformInfo(cl_platform_id platform, cl_platform_info param,
                    size_t size, void *value, size_t *ret)
{
  const char *str = NULL;
  cl_bool unloadable = CL_TRUE;
  size_t len = 0;
  (void)platform;
  switch (param) {
  case CL_PLATFORM_VENDOR: str = "icd2 test"; break;
  case CL_PLATFORM_NAME: str = "icd2 test platform"; break;
  case CL_PLATFORM_VERSION: str = "OpenCL 3.0"; break;
  case CL_PLATFORM_PROFILE: str = "FULL_PROFILE"; break;
  case CL_PLATFORM_EXTENSIONS: str = "cl_khr_icd cl_khr_icd_unloadable"; break;
  case CL_PLATFORM_ICD_SUFFIX_KHR: str = "ICD2"; break;
  case CL_PLATFORM_UNLOADABLE_KHR:
    len = sizeof(unloadable);
    if (value) { if (size < len) return CL_INVALID_VALUE; memcpy(value, &unloadable, len); }
    if (ret) *ret = len;
    return CL_SUCCESS;
  default: return CL_INVALID_VALUE;
  }
  len = strlen(str) + 1;
  if (value) { if (size < len) return CL_INVALID_VALUE; memcpy(value, str, len); }
  if (ret) *ret = len;
  return CL_SUCCESS;
}

static cl_int CL_API_CALL
testGetDeviceIDs(cl_platform_id platform, cl_device_type type,
                 cl_uint n, cl_device_id *devices, cl_uint *num)
{
  (void)platform; (void)n; (void)devices;
  if (!num) return CL_SUCCESS;
  switch (type) {
  case CL_DEVICE_TYPE_GPU: *num = 1; break;
  case CL_DEVICE_TYPE_CPU: *num = 0; break;
  case CL_DEVICE_TYPE_ALL: *num = 1; break;
  default: *num = 0; break;
  }
  return CL_SUCCESS;
}

static void * CL_API_CALL
testGetExtensionFunctionAddress(const char *name)
{
  if (!strcmp(name, "clIcdGetPlatformIDsKHR")) return (void *)testGetPlatformIDs;
  if (!strcmp(name, "clGetPlatformInfo")) return (void *)testGetPlatformInfo;
  if (!strcmp(name, "clGetDeviceIDs")) return (void *)testGetDeviceIDs;
  if (!strcmp(name, "clGetPlatformIDs")) return (void *)testGetPlatformIDs;
  return NULL;
}

CL_API_ENTRY cl_int CL_API_CALL
clIcdGetPlatformIDsKHR(cl_uint n, cl_platform_id *platforms, cl_uint *num)
{
  return testGetPlatformIDs(n, platforms, num);
}

CL_API_ENTRY cl_int CL_API_CALL
clGetPlatformInfo(cl_platform_id platform, cl_platform_info param,
                  size_t size, void *value, size_t *ret)
{
  return testGetPlatformInfo(platform, param, size, value, ret);
}

CL_API_ENTRY cl_int CL_API_CALL
clGetDeviceIDs(cl_platform_id platform, cl_device_type type,
               cl_uint n, cl_device_id *devices, cl_uint *num)
{
  return testGetDeviceIDs(platform, type, n, devices, num);
}

CL_API_ENTRY void * CL_API_CALL
clGetExtensionFunctionAddress(const char *name)
{
  return testGetExtensionFunctionAddress(name);
}

CL_API_ENTRY void * CL_API_CALL
clIcdGetFunctionAddressForPlatformKHR(cl_platform_id platform, const char *name)
{
  (void)platform;
  return testGetExtensionFunctionAddress(name);
}

CL_API_ENTRY cl_int CL_API_CALL
clIcdSetPlatformDispatchDataKHR(cl_platform_id platform, void *disp_data)
{
  struct test_platform *p = (struct test_platform *)platform;
  if (!p) return CL_INVALID_PLATFORM;
  p->disp_data = disp_data;
  return CL_SUCCESS;
}

__attribute__((constructor)) static void init_icd2(void)
{
  icd2_tag_dispatch.clGetPlatformIDs =
      (cl_int (CL_API_CALL *)(cl_uint, cl_platform_id *, cl_uint *))TEST_ICD2_TAG;
  icd2_tag_dispatch.clUnloadCompiler =
      (cl_int (CL_API_CALL *)(void))TEST_ICD2_TAG;
  test_platform.dispatch = &icd2_tag_dispatch;
}

static void log_event(const char *event)
{
  const char *path = getenv("OCL_ICD_UNLOAD_ORDER_LOG");
  FILE *f;
  if (!path) return;
  f = fopen(path, "a");
  if (!f) return;
  fprintf(f, "%s ICD2\n", event);
  fclose(f);
}
__attribute__((constructor)) static void on_load(void) { log_event("load"); }
__attribute__((destructor)) static void on_unload(void) { log_event("unload"); }
