/*
 * Small loader-overhead benchmark used for the C-vs-Rust comparison.
 *
 * Build (against either loader build tree):
 *   gcc -O2 -I<build> -I<src>/khronos-headers \
 *       -o bench_loader rust/bench/bench_loader.c -L<build>/.libs -lOpenCL
 * Run:
 *   OCL_ICD_VENDORS=<build>/vendors LD_LIBRARY_PATH=<build>/.libs \
 *       ./bench_loader platformids 5000000
 *   OCL_ICD_VENDORS=<build>/vendors LD_LIBRARY_PATH=<build>/.libs \
 *       ./bench_loader platforminfo 1000000
 *   OCL_ICD_VENDORS=<build>/vendors LD_LIBRARY_PATH=<build>/.libs \
 *       ./bench_loader init
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#define CL_TARGET_OPENCL_VERSION 310
#include <CL/opencl.h>

static double now_ns(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (double)ts.tv_sec * 1e9 + (double)ts.tv_nsec;
}

int main(int argc, char **argv) {
  const char *mode = argc > 1 ? argv[1] : "platformids";
  long iterations = argc > 2 ? atol(argv[2]) : 1000000;
  cl_uint n = 0;
  cl_int err;
  double start, elapsed;
  volatile cl_uint sink = 0;

  if (strcmp(mode, "init") == 0) {
    start = now_ns();
    err = clGetPlatformIDs(0, NULL, &n);
    elapsed = now_ns() - start;
    printf("init: err=%d platforms=%u %.0f ns\n", err, n, elapsed);
    return 0;
  }

  err = clGetPlatformIDs(0, NULL, &n);
  if (err != CL_SUCCESS || n == 0) {
    printf("no platforms: err=%d n=%u\n", err, n);
    return 1;
  }
  cl_platform_id *platforms = malloc(sizeof(*platforms) * n);
  err = clGetPlatformIDs(n, platforms, NULL);
  if (err != CL_SUCCESS) return 1;

  if (strcmp(mode, "platformids") == 0) {
    start = now_ns();
    for (long i = 0; i < iterations; i++) {
      cl_uint count = 0;
      err = clGetPlatformIDs(0, NULL, &count);
      sink += count;
    }
    elapsed = now_ns() - start;
    printf("platformids: %ld iterations, %.0f ns total, %.2f ns/call (sink=%u)\n",
           iterations, elapsed, elapsed / iterations, sink);
  } else if (strcmp(mode, "platforminfo") == 0) {
    size_t size = 0;
    err = clGetPlatformInfo(platforms[0], CL_PLATFORM_NAME, 0, NULL, &size);
    if (err != CL_SUCCESS) return 1;
    char *value = malloc(size);
    start = now_ns();
    for (long i = 0; i < iterations; i++) {
      size_t out = 0;
      err = clGetPlatformInfo(platforms[0], CL_PLATFORM_NAME, size, value, &out);
      sink += (cl_uint)out;
    }
    elapsed = now_ns() - start;
    printf("platforminfo: %ld iterations, %.0f ns total, %.2f ns/call (sink=%u)\n",
           iterations, elapsed, elapsed / iterations, sink);
    free(value);
  } else {
    fprintf(stderr, "unknown mode %s\n", mode);
    return 2;
  }
  free(platforms);
  return 0;
}
