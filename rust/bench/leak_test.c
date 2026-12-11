/* Minimal OpenCL client used for valgrind leak checks.  It deliberately
 * performs no heap allocation of its own. */
#define CL_TARGET_OPENCL_VERSION 310
#include <CL/opencl.h>

int main(void) {
  cl_uint count = 0;
  cl_platform_id platforms[16];
  char name[256];
  size_t size = 0;
  cl_uint i;
  cl_int err = clGetPlatformIDs(16, platforms, &count);
  if (err != CL_SUCCESS) return 0;
  if (count > 16) count = 16;
  for (i = 0; i < count; i++) {
    err = clGetPlatformInfo(platforms[i], CL_PLATFORM_NAME, sizeof(name), name, &size);
    if (err != CL_SUCCESS) return 2;
  }
  return 0;
}
