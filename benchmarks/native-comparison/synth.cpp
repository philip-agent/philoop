#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstddef>

#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#else
#define EXPORT
#endif

// hits: packed rows [frame, note, velocity, hardness]. out: planar stereo.
extern "C" EXPORT void strike(uint32_t rate, uint32_t frames, uint32_t events,
                               const double *hits, double *out) {
    if (!rate || !frames || !events || !hits || !out) return;
    constexpr double tau = 6.283185307179586476925286766559;
    constexpr double ratio[] = {1., 2.005, 3.87, 6.31};
    constexpr double weight[] = {1., .43, .25, .16};
    constexpr double decay[] = {3.2, 6., 10., 25.};
    auto *right = out + frames;
    for (uint32_t e = 0; e < events; ++e, hits += 4) {
        if (!(hits[0] >= 0 && hits[0] < frames)) continue;
        const auto i = static_cast<uint32_t>(hits[0]);
        const auto m = static_cast<uint32_t>(std::min(1.85 * rate, double(frames - i)));
        const double note = hits[1], velocity = hits[2];
        const double f = 440. * std::pow(2., (note - 69.) / 12.);
        const double h = hits[3] * velocity;
        const double pan = .5 + .35 * std::sin(note * 4.1 + double(i) / rate);
        const double l = std::sqrt(1. - pan), r = std::sqrt(pan);
        double bend_scale[4];
        for (int k = 0; k < 4; ++k) bend_scale[k] = h * std::pow(ratio[k], 1.3);
        for (uint32_t j = 0; j < m; ++j) {
            const double t = double(j) / rate;
            const double tremor = h * std::exp(-12. * t) * std::sin(tau * f * 1.414 * t);
            const double relaxation = 1. - std::exp(-27. * t);
            double modes = 0.;
            for (int k = 0; k < 4; ++k) {
                const double bend = bend_scale[k] * relaxation;
                modes += weight[k] * std::exp(-decay[k] * t)
                       * std::sin(tau * f * ratio[k] * t + bend + tremor);
            }
            const double tail = std::min(1., double(m - 1 - j) / 192.);
            modes *= velocity * (1. - std::exp(-850. * t)) * tail;
            out[i + j] += l * modes;
            right[i + j] += r * modes;
        }
    }
}
