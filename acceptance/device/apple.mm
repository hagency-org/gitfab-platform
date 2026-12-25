#import <Foundation/Foundation.h>
#import <Metal/Metal.h>

constexpr auto device = "apple";
#include "probe.hpp"

static bool compute(unsigned *output) {
    @autoreleasepool {
        id<MTLDevice> gpu = MTLCreateSystemDefaultDevice();
        if (!gpu || ![gpu supportsFamily:MTLGPUFamilyApple1]) return false;
        NSString *source = @"#include <metal_stdlib>\n"
            "kernel void check(device uint* result [[buffer(0)]],"
            " uint i [[thread_position_in_grid]]){ result[i] = i * i + 7; }";
        auto lib = [gpu newLibraryWithSource:source options:nil error:nil];
        if (!lib) return false;
        auto fn = [lib newFunctionWithName:@"check"];
        auto pipeline = [gpu newComputePipelineStateWithFunction:fn error:nil];
        size_t bytes = sizeof(unsigned) * elements;
        auto buffer = [gpu newBufferWithLength:bytes options:MTLResourceStorageModeShared];
        auto queue = [gpu newCommandQueue];
        auto cmd = [queue commandBuffer];
        auto encoder = [cmd computeCommandEncoder];
        if (!pipeline || !buffer || !encoder) return false;
        [encoder setComputePipelineState:pipeline];
        [encoder setBuffer:buffer offset:0 atIndex:0];
        [encoder dispatchThreads:MTLSizeMake(elements, 1, 1)
            threadsPerThreadgroup:MTLSizeMake(64, 1, 1)];
        [encoder endEncoding];
        [cmd commit];
        [cmd waitUntilCompleted];
        if (cmd.status != MTLCommandBufferStatusCompleted) return false;
        std::memcpy(output, buffer.contents, bytes);
        return true;
    }
}
