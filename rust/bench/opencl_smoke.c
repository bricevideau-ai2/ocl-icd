/* Minimal real-OpenCL smoke test (vector add) used to compare the loaders
 * against a real ICD.  Not part of make check because CI runners have no GPU. */
#define CL_TARGET_OPENCL_VERSION 120
#include <CL/opencl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char source[] =
    "__kernel void add(__global const float *a, __global const float *b,\n"
    "                  __global float *c) {\n"
    "  size_t i = get_global_id(0);\n"
    "  c[i] = a[i] + b[i];\n"
    "}\n";

#define CHECK(call) do { cl_int e = (call); if (e != CL_SUCCESS) { \
  fprintf(stderr, "%s failed: %d\n", #call, e); return 1; } } while (0)

int main(void) {
  cl_platform_id platform;
  cl_device_id device;
  cl_uint count = 0;
  CHECK(clGetPlatformIDs(1, &platform, &count));
  if (count == 0) return 1;
  CHECK(clGetDeviceIDs(platform, CL_DEVICE_TYPE_ALL, 1, &device, &count));
  cl_int err;
  cl_context ctx = clCreateContext(NULL, 1, &device, NULL, NULL, &err);
  CHECK(err);
  cl_command_queue queue = clCreateCommandQueue(ctx, device, 0, &err);
  CHECK(err);
  enum { N = 256 };
  float a[N], b[N], c[N];
  for (int i = 0; i < N; i++) { a[i] = (float)i; b[i] = (float)(2 * i); c[i] = -1.0f; }
  cl_mem ba = clCreateBuffer(ctx, CL_MEM_READ_ONLY | CL_MEM_COPY_HOST_PTR, sizeof(a), a, &err);
  CHECK(err);
  cl_mem bb = clCreateBuffer(ctx, CL_MEM_READ_ONLY | CL_MEM_COPY_HOST_PTR, sizeof(b), b, &err);
  CHECK(err);
  cl_mem bc = clCreateBuffer(ctx, CL_MEM_WRITE_ONLY, sizeof(c), NULL, &err);
  CHECK(err);
  const char *src = source;
  cl_program program = clCreateProgramWithSource(ctx, 1, &src, NULL, &err);
  CHECK(err);
  CHECK(clBuildProgram(program, 1, &device, "", NULL, NULL));
  cl_kernel kernel = clCreateKernel(program, "add", &err);
  CHECK(err);
  CHECK(clSetKernelArg(kernel, 0, sizeof(ba), &ba));
  CHECK(clSetKernelArg(kernel, 1, sizeof(bb), &bb));
  CHECK(clSetKernelArg(kernel, 2, sizeof(bc), &bc));
  size_t global = N;
  CHECK(clEnqueueNDRangeKernel(queue, kernel, 1, NULL, &global, NULL, 0, NULL, NULL));
  CHECK(clEnqueueReadBuffer(queue, bc, CL_TRUE, 0, sizeof(c), c, 0, NULL, NULL));
  for (int i = 0; i < N; i++) {
    if (c[i] != a[i] + b[i]) { fprintf(stderr, "mismatch at %d: %f\n", i, c[i]); return 1; }
  }
  printf("OpenCL vector add OK (%u platform(s))\n", count);
  clReleaseMemObject(ba); clReleaseMemObject(bb); clReleaseMemObject(bc);
  clReleaseKernel(kernel); clReleaseProgram(program);
  clReleaseCommandQueue(queue); clReleaseContext(ctx);
  return 0;
}
