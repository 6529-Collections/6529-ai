// gpuleak: what one CUDA program leaves in GPU memory for the next.
//   gpuleak write MIB   fills MIB MiB with 0xA5 and exits without freeing it
//   gpuleak read MIB    allocates MIB MiB, reads it without writing it first,
//                       and prints how many bytes are 0xA5 and how many are 0
#include <cstdio>
#include <cstring>
#include <cuda_runtime.h>

__global__ void fill(unsigned char *p, size_t n, unsigned char v) {
  for (size_t i = blockIdx.x * (size_t)blockDim.x + threadIdx.x; i < n; i += (size_t)gridDim.x * blockDim.x) p[i] = v;
}

__global__ void count(const unsigned char *p, size_t n, unsigned long long *hits, unsigned long long *zeros) {
  unsigned long long h = 0, z = 0;
  for (size_t i = blockIdx.x * (size_t)blockDim.x + threadIdx.x; i < n; i += (size_t)gridDim.x * blockDim.x) {
    h += p[i] == 0xA5;
    z += p[i] == 0;
  }
  atomicAdd(hits, h);
  atomicAdd(zeros, z);
}

static size_t number(const char *s) {
  size_t n = 0;
  for (; *s >= '0' && *s <= '9'; s++) n = n * 10 + (size_t)(*s - '0');
  return n;
}

int main(int argc, char **argv) {
  if (argc != 3) {
    fprintf(stderr, "usage: gpuleak write|read MIB\n");
    return 2;
  }
  size_t n = number(argv[2]) << 20;
  unsigned char *p = nullptr;
  cudaError_t e = cudaMalloc(&p, n);
  if (e != cudaSuccess) {
    fprintf(stderr, "cudaMalloc of %zu bytes: %s\n", n, cudaGetErrorString(e));
    return 1;
  }
  if (strcmp(argv[1], "write") == 0) {
    fill<<<4096, 256>>>(p, n, 0xA5);
    e = cudaDeviceSynchronize();
    printf("wrote %zu bytes of 0xA5: %s\n", n, cudaGetErrorString(e));
    return e == cudaSuccess ? 0 : 1;
  }
  unsigned long long *c = nullptr;
  cudaMalloc(&c, 2 * sizeof(unsigned long long));
  cudaMemset(c, 0, 2 * sizeof(unsigned long long));
  count<<<4096, 256>>>(p, n, c, c + 1);
  unsigned long long got[2] = {0, 0};
  e = cudaMemcpy(got, c, sizeof got, cudaMemcpyDeviceToHost);
  printf("read %zu bytes: %llu of 0xA5, %llu of 0, %s\n", n, got[0], got[1], cudaGetErrorString(e));
  return e == cudaSuccess ? 0 : 1;
}
