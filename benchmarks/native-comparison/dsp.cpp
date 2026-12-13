// C++17. Build with strict arithmetic and -ffp-contract=off.
// Caller owns all buffers. Input, gain, output and state storage must be disjoint.
#include <algorithm>
#include <cstddef>
#include <cstdint>

#ifdef _WIN32
#define API extern "C" __declspec(dllexport)
#else
#define API extern "C"
#endif

// Pointers already point at the block's first frame. The pitch between
// channels is stride floats, even for a short final block.
API void process(std::uint32_t kind, std::uint32_t count, std::uint32_t stride,
                 const float* __restrict src, const float* __restrict gain,
                 float* __restrict out, float* __restrict state) {
    if (count == 0 || count > stride || kind > 1) return;
    std::fill_n(out, count, 0.0f);
    std::fill_n(out + stride, count, 0.0f);
    for (std::size_t ch = 0; ch < 16; ++ch) {
        const auto* x = src + ch * stride;
        const auto* g = gain + ch * stride;
        auto* y = out + (ch % 2) * stride;
        if (kind == 0) {
            for (std::size_t i = 0; i < count; ++i)
                y[i] += x[i] * g[i];
        } else {
            float low = state[2 * ch];
            float smoothed = state[2 * ch + 1];
            for (std::size_t i = 0; i < count; ++i) {
                low += 0.12f * (x[i] - low);
                const float highpassed = x[i] - low;
                smoothed += 0.35f * (highpassed - smoothed);
                y[i] += smoothed * g[i];
            }
            state[2 * ch] = low;
            state[2 * ch + 1] = smoothed;
        }
    }
}

// Match examples/glass/space.py with NumPy 2.x. The fixed-gain sum is
// float32. The movement curve promotes all subsequent arithmetic to float64.
API void orbit(std::uint32_t count, const float* __restrict quad,
               const double* __restrict move, double* __restrict out) {
    if (count == 0) return;
    const std::size_t n = count;
    const float* a = quad;
    const float* b = quad + n;
    const float* d = quad + 2 * n;
    const float* e = quad + 3 * n;
    for (std::size_t i = 0; i < n; ++i) {
        const double m = move[i];
        out[i] = (a[i] + 0.53f * b[i]) + m * e[i] + (1.0 - m) * d[i];
        out[n + i] = (d[i] + 0.53f * e[i]) + m * b[i] + (1.0 - m) * a[i];
    }
}
