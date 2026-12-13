// One common host for every DSP implementation. No device is opened.
// The paced test writes DRY input to disk before monitoring could modify it.
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <thread>
#include <vector>
#include <immintrin.h>

using namespace std::chrono;
using Clock = steady_clock;
using U = uint32_t;
using Kernel = void (*)(U, U, U, const float*, const float*, float*, float*);
constexpr U channels = 16;
constexpr U hz = 48000;
static_assert(std::atomic<U>::is_always_lock_free);

struct Ring {
    const U size, block;
    std::vector<float> samples;
    std::vector<U> origin;
    alignas(64) std::atomic<U> head{0};
    alignas(64) std::atomic<U> tail{0};
    std::atomic<bool> done{false};
    bool failed = false;  // read after join
    Ring(U cap, U n) : size(cap), block(n), samples(size_t(cap)*channels*n), origin(cap) {}

    // Single producer. A full queue never blocks the monitor.
    U push(const float* src, U stride, U pos, U count) {
        U h = head.load(std::memory_order_relaxed);
        U used = h-tail.load(std::memory_order_acquire);
        if (used == size) return 0;
        U slot = h%size;
        float* dst = samples.data()+size_t(slot)*channels*block;
        for (U c=0; c<channels; ++c)
            std::memcpy(dst+c*block, src+size_t(c)*stride+pos, count*sizeof(float));
        origin[slot] = pos;
        head.store(h+1, std::memory_order_release);
        return used+1;
    }

    // Independent consumer writes interleaved little-endian float32 PCM.
    // Preserve the timeline on overflow. Missing regions are silent and
    // identified per block in the returned log, never silently concatenated.
    void drain(std::FILE* file, U frames, U stall_ms) {
        std::vector<float> packed(channels*block);
        std::vector<float> silence(channels*block, 0);
        auto write = [&](const float* ptr, U n) {
            if (std::fwrite(ptr, sizeof(float)*channels, n, file)!=n) failed=true;
        };
        U cursor=0, t=0;
        auto fill = [&](U until) {
            while (cursor<until) {
                U n=std::min(block, until-cursor);
                write(silence.data(),n);
                cursor+=n;
            }
        };
        while (true) {
            if (t==head.load(std::memory_order_acquire)) {
                if (done.load(std::memory_order_acquire) && t==head.load(std::memory_order_acquire)) break;
                std::this_thread::sleep_for(microseconds(100));
                continue;
            }
            if (t==8 && stall_ms) std::this_thread::sleep_for(milliseconds(stall_ms));
            U slot=t%size;
            U pos=origin[slot];
            U n=std::min(block,frames-pos);
            fill(pos);
            const float* src=samples.data()+size_t(slot)*channels*block;
            for (U i=0; i<n; ++i)
                for (U c=0; c<channels; ++c)
                    packed[i*channels+c]=src[c*block+i];
            write(packed.data(), n);
            cursor+=n;
            tail.store(++t, std::memory_order_release);
        }
        fill(frames);
        if (std::fclose(file)) failed=true;
    }
};

// With capacity=0 run unpaced and only time processing. Otherwise the
// normal-priority producer spins to absolute releases on one logical CPU.
// Each row is (service ns, wake lateness ns, ring occupancy or 0 on drop).
extern "C" __declspec(dllexport) int drive(
    Kernel process,U kind,U frames,U block,const float* src,const float* gain,
    float* out,float* state,double* timings,U capacity,U stall_ms,const wchar_t* file_path) {
    if (!block || !frames || !process) return 1;
    Ring ring(capacity,block);
    std::thread writer;
    if (capacity) {
        auto* f=_wfopen(file_path,L"wb");
        if (!f) return 2;
        writer=std::thread([&ring,f,frames,stall_ms]{ring.drain(f,frames,stall_ms);});
    }
    auto epoch=Clock::now()+milliseconds(2);
    for (U pos=0; pos<frames; ) {
        U n=std::min(block, frames-pos);
        auto target=epoch+nanoseconds(int64_t(pos)*1000000000LL/hz);
        if (capacity) while (Clock::now()<target) _mm_pause();
        auto start=Clock::now();
        U queued=capacity ? ring.push(src,frames,pos,n) : 0;
        process(kind,n,frames,src+pos,gain+pos,out+pos,state);
        auto stop=Clock::now();
        *timings++=double(duration_cast<nanoseconds>(stop-start).count());
        *timings++=capacity ? double(duration_cast<nanoseconds>(start-target).count()) : 0;
        *timings++=double(queued);
        pos+=n;
    }
    if (capacity) {
        ring.done.store(true,std::memory_order_release);
        writer.join();
    }
    return ring.failed ? 3 : 0;
}
