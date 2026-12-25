#if defined(__HIP_PLATFORM_AMD__)
#include <hip/hip_runtime.h>
constexpr auto device = "amd";
#define GPU(name) hip##name
#elif defined(__CUDACC__)
#include <cuda_runtime.h>
constexpr auto device = "nvidia";
#define GPU(name) cuda##name
#else
#error "Use the AMD HIP or NVIDIA CUDA compiler"
#endif
#include "probe.hpp"

__global__ void calculate(unsigned *results) {
    const unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    results[i] = i * i + 7;
}

static bool compute(unsigned *output) {
    unsigned *buffer = nullptr;
    const size_t bytes = sizeof(unsigned) * elements;
    if (GPU(Malloc)(reinterpret_cast<void **>(&buffer), bytes) != GPU(Success))
        return false;
    calculate<<<elements / 64, 64>>>(buffer);
    const bool ok = GPU(GetLastError)() == GPU(Success) &&
                    GPU(DeviceSynchronize)() == GPU(Success) &&
                    GPU(Memcpy)(output, buffer, bytes, GPU(MemcpyDeviceToHost)) == GPU(Success);
    return GPU(Free)(buffer) == GPU(Success) && ok;
}
