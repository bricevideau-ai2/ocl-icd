/* Checks the loader-specific entry points' argument validation.  This is
 * independent of the ICD in use, so it can run with the dummy ICDs. */
#define CL_TARGET_OPENCL_VERSION 310
#include <CL/opencl.h>
#include <stdio.h>

static int failures = 0;
#define EXPECT(label, cond) do { if (!(cond)) { \
  fprintf(stderr, "FAIL: %s\n", label); failures++; } } while (0)

int main(void)
{
  cl_int err;
  cl_context ctx;
  cl_context_properties props_null[] = { CL_CONTEXT_PLATFORM, 0, 0 };
  cl_context_properties props_bad[] = { CL_CONTEXT_PLATFORM, 1, 0 };
  cl_context_properties props_empty[] = { 0 };
  cl_device_id dev = NULL;

  err = 0;
  ctx = clCreateContext(props_null, 0, NULL, NULL, NULL, &err);
  EXPECT("clCreateContext NULL platform", ctx == NULL && err == CL_INVALID_PLATFORM);
  err = 0;
  ctx = clCreateContext(props_bad, 0, NULL, NULL, NULL, &err);
  EXPECT("clCreateContext bad platform", ctx == NULL && err == CL_INVALID_PLATFORM);
  err = 0;
  ctx = clCreateContext(NULL, 0, NULL, NULL, NULL, &err);
  EXPECT("clCreateContext no devices", ctx == NULL && err == CL_INVALID_VALUE);
  err = 0;
  ctx = clCreateContext(NULL, 1, &dev, NULL, NULL, &err);
  EXPECT("clCreateContext null device", ctx == NULL && err == CL_INVALID_DEVICE);

  err = 0;
  ctx = clCreateContextFromType(props_null, CL_DEVICE_TYPE_CPU, NULL, NULL, &err);
  EXPECT("clCreateContextFromType NULL platform", ctx == NULL && err == CL_INVALID_PLATFORM);
  err = 0;
  ctx = clCreateContextFromType(props_empty, CL_DEVICE_TYPE_CPU, NULL, NULL, &err);
  EXPECT("clCreateContextFromType empty properties", ctx == NULL && err == CL_INVALID_PLATFORM);

  EXPECT("clGetGLContextInfoKHR NULL platform",
         clGetGLContextInfoKHR(props_null, CL_CURRENT_DEVICE_FOR_GL_CONTEXT_KHR,
                               0, NULL, NULL) == CL_INVALID_PLATFORM);
  EXPECT("clGetGLContextInfoKHR empty properties",
         clGetGLContextInfoKHR(props_empty, CL_CURRENT_DEVICE_FOR_GL_CONTEXT_KHR,
                               0, NULL, NULL) == CL_INVALID_PLATFORM);

  EXPECT("clWaitForEvents zero", clWaitForEvents(0, NULL) == CL_INVALID_VALUE);
  EXPECT("clWaitForEvents null list", clWaitForEvents(1, NULL) == CL_INVALID_VALUE);
  {
    cl_event event = NULL;
    EXPECT("clWaitForEvents null event", clWaitForEvents(1, &event) == CL_INVALID_EVENT);
  }
  EXPECT("clUnloadCompiler", clUnloadCompiler() == CL_SUCCESS);
  EXPECT("clGetExtensionFunctionAddress NULL",
         clGetExtensionFunctionAddress(NULL) == NULL);
  EXPECT("clGetPlatformIDs both null",
         clGetPlatformIDs(0, NULL, NULL) == CL_INVALID_VALUE);
  EXPECT("clGetPlatformIDs zero entries with array",
         clGetPlatformIDs(0, (cl_platform_id *)1, NULL) == CL_INVALID_VALUE);

  if (failures) return 1;
  printf("specific API tests: OK\n");
  return 0;
}
