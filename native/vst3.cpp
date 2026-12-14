// Windows x64, offline effects only. All plugin calls belong in a disposable worker.
// Only the VST3 interface headers are needed. See docs/vst3.md for SDK versions.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <algorithm>
#include <cstdio>
#include <cstring>
#include <new>
#include <stdexcept>
#include <unordered_set>
#include <vector>
#include <pluginterfaces/base/ibstream.h>
#include <pluginterfaces/vst/ivstaudioprocessor.h>
#include <pluginterfaces/vst/ivsteditcontroller.h>
#include <pluginterfaces/vst/ivsthostapplication.h>
#include <pluginterfaces/vst/ivstparameterchanges.h>
#include <pluginterfaces/vst/ivstprocesscontext.h>

namespace {
using namespace Steinberg;
using namespace Steinberg::Vst;

constexpr int32 maxBlock = 512;
constexpr int64 maxState = 64 << 20;

// C ABI shared with core/src/batch/plugin.rs. Pointers are valid until airlathe_free.
struct Change { int32 frame; ParamID id; double value; };
struct Parameter {
    ParamID id;
    int32 steps, flags;
    double initial, value;
    String128 name, unit;
};
struct Result {
    char error[256], name[64], vendor[64], version[64];
    TUID cid;
    int32 classes, inputs, outputs, inputBuses, outputBuses;
    uint32 latency, tail;
    int32 count;
    Parameter* params;
    uint8* state;
    int32 stateSize;
};
static_assert(sizeof(void*) == 8 && sizeof(Parameter) == 544 && sizeof(Result) == 520);

void check(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

// Host-owned interfaces. The host lives until plugin shutdown. The SDK's
// stream and parameter pointers are borrowed only during the respective call.
template<class Interface, const TUID& ID>
struct Borrowed : Interface {
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override {
        *obj = nullptr;
        if (memcmp(iid, ID, 16) && memcmp(iid, FUnknown_iid, 16)) return kNoInterface;
        *obj = static_cast<Interface*>(this);
        addRef();
        return kResultOk;
    }
    uint32 PLUGIN_API addRef() override { return 1; }
    uint32 PLUGIN_API release() override { return 1; }
};

struct Host : Borrowed<IHostApplication, IHostApplication_iid> {
    tresult PLUGIN_API getName(String128 name) override {
        memcpy(name, u"Airlathe", sizeof(u"Airlathe"));
        return kResultOk;
    }
    tresult PLUGIN_API createInstance(TUID, TUID, void** obj) override {
        *obj = nullptr;
        return kNoInterface;
    }
};

struct Stream : Borrowed<IBStream, IBStream_iid> {
    std::vector<uint8> data;
    int64 cursor = 0;
    bool overflow = false;

    tresult PLUGIN_API read(void* dest, int32 n, int32* actual) override {
        if (actual) *actual = 0;
        if (!dest || n < 0) return kInvalidArgument;
        auto count = std::min<int64>(n, std::max<int64>(0, int64(data.size()) - cursor));
        if (count) memcpy(dest, data.data() + cursor, count);
        cursor += count;
        if (actual) *actual = int32(count);
        return count == n ? kResultOk : kResultFalse;
    }
    tresult PLUGIN_API write(void* src, int32 n, int32* actual) override {
        if (actual) *actual = 0;
        if (!src || n < 0) return kInvalidArgument;
        if (cursor + n > maxState) {
            overflow = true;
            return kOutOfMemory;
        }
        if (cursor + n > int64(data.size())) data.resize(cursor + n);
        if (n) memcpy(data.data() + cursor, src, n);
        cursor += n;
        if (actual) *actual = n;
        return kResultOk;
    }
    tresult PLUGIN_API seek(int64 offset, int32 mode, int64* pos) override {
        if (mode < kIBSeekSet || mode > kIBSeekEnd) return kInvalidArgument;
        int64 base = mode == kIBSeekSet ? 0 : mode == kIBSeekCur ? cursor : int64(data.size());
        if (offset < -base || offset > maxState - base) return kInvalidArgument;
        cursor = base + offset;
        if (pos) *pos = cursor;
        return kResultOk;
    }
    tresult PLUGIN_API tell(int64* pos) override {
        if (!pos) return kInvalidArgument;
        *pos = cursor;
        return kResultOk;
    }
};

// Each change is a step at the first sample of a variable-length block.
// A single point at a later offset would imply interpolation from the prior value.
struct Queue : Borrowed<IParamValueQueue, IParamValueQueue_iid> {
    Change change{};
    ParamID PLUGIN_API getParameterId() override { return change.id; }
    int32 PLUGIN_API getPointCount() override { return 1; }
    tresult PLUGIN_API getPoint(int32 i, int32& offset, double& value) override {
        if (i != 0) return kInvalidArgument;
        offset = 0;
        value = change.value;
        return kResultOk;
    }
    tresult PLUGIN_API addPoint(int32, double, int32&) override { return kNotImplemented; }
};

struct Changes : Borrowed<IParameterChanges, IParameterChanges_iid> {
    std::vector<Queue> queues;
    int32 PLUGIN_API getParameterCount() override { return int32(queues.size()); }
    IParamValueQueue* PLUGIN_API getParameterData(int32 i) override {
        return i >= 0 && i < getParameterCount() ? &queues[i] : nullptr;
    }
    IParamValueQueue* PLUGIN_API addParameterData(const ParamID&, int32&) override { return nullptr; }
};

struct Session {
    Host host;
    HMODULE module = nullptr;
    bool (*exitDll)() = nullptr;
    IPluginFactory* factory = nullptr;
    IComponent* component = nullptr;
    IAudioProcessor* processor = nullptr;
    IEditController* controller = nullptr;
    bool initialized = false, separateController = false, active = false, processing = false;

    ~Session() {
        if (processing) processor->setProcessing(false);
        if (active) component->setActive(false);
        if (separateController) controller->terminate();
        if (controller) controller->release();
        if (processor) processor->release();
        if (initialized) component->terminate();
        if (component) component->release();
        if (factory) factory->release();
        if (exitDll) exitDll();
        if (module) FreeLibrary(module);
    }

    void open(const wchar_t* path, int32 index, Result& result) {
        module = LoadLibraryExW(path, nullptr,
                                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        check(module, "Unable to load x64 VST3 module or its dependencies");
        auto symbol = [this](const char* name) {
            return reinterpret_cast<void*>(GetProcAddress(module, name));
        };
        auto getFactory = reinterpret_cast<GetFactoryProc>(symbol("GetPluginFactory"));
        check(getFactory, "Missing VST3 GetPluginFactory");
        auto initDll = reinterpret_cast<bool(*)()>(symbol("InitDll"));
        check(!initDll || initDll(), "VST3 InitDll failed");
        exitDll = reinterpret_cast<bool(*)()>(symbol("ExitDll"));
        factory = getFactory();
        check(factory, "Missing VST3 factory");

        PFactoryInfo vendor{};
        factory->getFactoryInfo(&vendor);
        memcpy(result.vendor, vendor.vendor, sizeof(result.vendor));
        int selected = -1;
        for (int i = 0, n = factory->countClasses(); i < n; ++i) {
            PClassInfo info{};
            if (factory->getClassInfo(i, &info) != kResultOk ||
                strncmp(info.category, kVstAudioEffectClass, sizeof(info.category))) continue;
            if (result.classes++ == index) {
                selected = i;
                memcpy(result.name, info.name, sizeof(result.name));
                memcpy(result.cid, info.cid, sizeof(result.cid));
            }
        }
        check(selected >= 0, "Invalid VST3 audio class index");
        IPluginFactory2* extended = nullptr;
        if (factory->queryInterface(IPluginFactory2_iid, (void**)&extended) == kResultOk) {
            PClassInfo2 info{};
            if (extended->getClassInfo2(selected, &info) == kResultOk) {
                if (info.vendor[0]) memcpy(result.vendor, info.vendor, sizeof(result.vendor));
                memcpy(result.version, info.version, sizeof(result.version));
            }
            extended->release();
        }
        check(factory->createInstance(result.cid, IComponent_iid, (void**)&component) == kResultOk,
              "Cannot instantiate VST3 component");
        component->setIoMode(kOfflineProcessing);
        check(component->initialize(&host) == kResultOk, "VST3 initialization failed");
        initialized = true;
        check(component->queryInterface(IAudioProcessor_iid, (void**)&processor) == kResultOk,
              "Missing VST3 audio processor");
        if (component->queryInterface(IEditController_iid, (void**)&controller) != kResultOk) {
            TUID id{};
            if (component->getControllerClassId(id) == kResultOk) {
                check(factory->createInstance(id, IEditController_iid, (void**)&controller) == kResultOk &&
                      controller->initialize(&host) == kResultOk, "Cannot initialize VST3 controller");
                separateController = true;
            }
        }
    }

    void inspect(Result& result, const uint8* state, int32 size) {
        Stream stream;
        if (state) {
            check(size >= 0 && size <= maxState, "Invalid VST3 state size");
            stream.data.assign(state, state + size);
            check(component->setState(&stream) == kResultOk, "VST3 state rejected");
        } else if (component->getState(&stream) != kResultOk) {
            stream.data.clear();
        }
        check(!stream.overflow, "VST3 state exceeds 64 MiB");
        result.stateSize = stream.data.empty() ? -1 : int32(stream.data.size());
        if (separateController && !stream.data.empty()) {
            stream.cursor = 0;
            controller->setComponentState(&stream);
        }
        auto width = [&](BusDirection dir, int32& buses) {
            int32 channels = 0;
            buses = component->getBusCount(kAudio, dir);
            for (int32 i = 0; i < buses; ++i) {
                BusInfo info{};
                check(component->getBusInfo(kAudio, dir, i, info) == kResultOk, "VST3 bus query failed");
                channels += info.channelCount;
            }
            return channels;
        };
        result.inputs = width(kInput, result.inputBuses);
        result.outputs = width(kOutput, result.outputBuses);
        result.latency = processor->getLatencySamples();
        result.tail = processor->getTailSamples();
        result.count = controller ? controller->getParameterCount() : 0;
        check(result.count >= 0 && result.count <= 100000, "Invalid VST3 parameter count");
        result.params = new Parameter[result.count]{};
        for (int32 i = 0; i < result.count; ++i) {
            ParameterInfo info{};
            check(controller->getParameterInfo(i, info) == kResultOk, "VST3 parameter query failed");
            Parameter& p = result.params[i];
            p.id = info.id;
            p.steps = info.stepCount;
            p.flags = info.flags;
            p.initial = info.defaultNormalizedValue;
            p.value = controller->getParamNormalized(info.id);
            memcpy(p.name, info.title, sizeof(p.name));
            memcpy(p.unit, info.units, sizeof(p.unit));
        }
    }

    void render(Result& result, float* in, float* out, int32 channels, int32 frames,
                int32 rate, const Change* changes, int32 count) {
        check(result.inputBuses == 1 && result.outputBuses == 1 &&
              result.inputs == channels && result.outputs == channels,
              "VST3 needs one default input and output bus matching the supplied channel count");
        std::unordered_set<ParamID> writable;
        for (int i = 0; i < result.count; ++i)
            if (!(result.params[i].flags & ParameterInfo::kIsReadOnly)) writable.insert(result.params[i].id);
        for (int i = 0; i < count; ++i)
            check(writable.count(changes[i].id), "Unknown or read-only VST3 parameter");

        check(processor->canProcessSampleSize(kSample32) == kResultOk, "VST3 requires another sample format");
        ProcessSetup setup{kOffline, kSample32, maxBlock, double(rate)};
        check(processor->setupProcessing(setup) == kResultOk, "VST3 offline setup failed");
        check(component->activateBus(kAudio, kInput, 0, true) == kResultOk &&
              component->activateBus(kAudio, kOutput, 0, true) == kResultOk, "VST3 bus activation failed");
        check(component->setActive(true) == kResultOk, "VST3 activation failed");
        active = true;
        auto status = processor->setProcessing(true);
        check(status == kResultOk || status == kNotImplemented, "VST3 start failed");
        processing = true;

        std::vector<float*> src(channels), dst(channels);
        AudioBusBuffers input, output;
        input.numChannels = output.numChannels = channels;
        input.channelBuffers32 = src.data();
        output.channelBuffers32 = dst.data();
        ProcessContext context{};
        context.state = ProcessContext::kPlaying;
        context.sampleRate = rate;
        Changes incoming;
        ProcessData data;
        data.processMode = kOffline;
        data.numInputs = data.numOutputs = 1;
        data.inputs = &input;
        data.outputs = &output;
        data.processContext = &context;
        data.inputParameterChanges = &incoming;
        int32 cursor = 0, frame = 0;
        while (frame < frames) {
            incoming.queues.clear();
            while (cursor < count && changes[cursor].frame == frame) {
                const Change& step = changes[cursor++];
                controller->setParamNormalized(step.id, step.value);
                incoming.queues.emplace_back().change = step;
            }
            int32 end = cursor < count ? changes[cursor].frame : frames;
            check(end > frame && end <= frames, "VST3 events must be ordered and in range");
            data.numSamples = std::min(end - frame, maxBlock);
            context.projectTimeSamples = frame;
            input.silenceFlags = output.silenceFlags = 0;
            for (int32 c = 0; c < channels; ++c) {
                size_t pos = size_t(c) * frames + frame;
                src[c] = in + pos;
                dst[c] = out + pos;
            }
            check(processor->process(data) == kResultOk, "VST3 block processing failed");
            frame += data.numSamples;
        }
        processor->setProcessing(false);
        processing = false;
        component->setActive(false);
        active = false;
        Stream saved;
        result.stateSize = -1;
        if (component->getState(&saved) == kResultOk && !saved.data.empty()) {
            result.stateSize = int32(saved.data.size());
            result.state = new uint8[result.stateSize];
            memcpy(result.state, saved.data.data(), result.stateSize);
        }
        check(!saved.overflow, "VST3 state exceeds 64 MiB");
    }
};
} // namespace

extern "C" __declspec(dllexport) Result* airlathe_run(
    const wchar_t* path, int index, float* input, float* output, int channels, int frames,
    int rate, const Change* changes, int count, const unsigned char* state, int stateSize) {
    auto* result = new (std::nothrow) Result{};
    if (!result) return nullptr;
    try {
        Session session;
        session.open(path, index, *result);
        session.inspect(*result, state, stateSize);
        if (input) session.render(*result, input, output, channels, frames, rate, changes, count);
    } catch (const std::exception& e) {
        std::snprintf(result->error, sizeof(result->error), "%s", e.what());
    } catch (...) {
        std::snprintf(result->error, sizeof(result->error), "Unknown VST3 exception");
    }
    return result;
}

extern "C" __declspec(dllexport) void airlathe_free(Result* result) {
    delete[] result->params;
    delete[] result->state;
    delete result;
}
