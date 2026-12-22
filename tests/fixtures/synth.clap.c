/* Tiny native CLAP 0-input instrument fixture for Philoop integration tests.
   Supports CLAP note ports, CLAP_EVENT_NOTE_ON/OFF, gain param with
   value_to_text/text_to_value, and state save/load. No external SDK needed. */
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#else
#define EXPORT __attribute__((visibility("default")))
#endif

typedef uint32_t U;
typedef const void *Ref;
typedef const char *Text;
typedef struct { U major, minor, revision; } Version;
typedef struct {
    Version abi;
    Text id, name, vendor, url, manual, support, version, description;
    const Text *features;
} Descriptor;
static const Text features[] = {"instrument", "synthesizer", "stereo", NULL};
static const Descriptor desc = {{1,2,0}, "org.philoop.synth", "Test Synth", "Philoop",
                                "", "", "", "1.0", "Synthetic CLAP instrument fixture", features};
typedef struct {
    U id, flags;
    Ref cookie;
    char name[256], module[1024];
    double min, max, def;
} Param;
typedef struct {
    U id;
    char name[256];
    U flags, width;
    Text layout;
    U pair;
} AudioPort;
typedef struct {
    U id;
    U supported_dialects;
    U preferred_dialect;
    char name[256];
} NotePort;
typedef struct {
    U size, offset;
    uint16_t space, type;
    U flags;
} Header;
typedef struct {
    Header h;
    int32_t note_id;
    int16_t port, channel, key;
    double velocity;
} NoteEvent;
typedef struct {
    Header h;
    U id;
    Ref cookie;
    int32_t note_id;
    int16_t port, channel, key;
    double value;
} ParamEvent;
typedef struct {
    float **f32;
    double **f64;
    U channels, latency;
    uint64_t constant_mask;
} Audio;
typedef struct {
    Ref data;
    U (*size)(Ref);
    const Header *(*get)(Ref, U);
} Events;
typedef struct {
    int64_t clock;
    U frames;
    Ref transport;
    Audio *in, *out;
    U n_in, n_out;
    const Events *events;
    Ref outgoing;
} Block;
typedef struct {
    Ref data;
    int64_t (*transfer)(Ref, void *, uint64_t);
} Stream;

static double gain = 0.5;
static double sr = 48000.0;
static bool active = false, running = false;
static bool note_on = false;
static int current_key = 60;
static double velocity = 0.0;
static double phase = 0.0;

static bool init(Ref p) {
    gain = 0.5;
    note_on = false;
    phase = 0.0;
    return true;
}
static void noop(Ref p) {}
static bool activate(Ref p, double rate, U min, U max) {
    sr = rate;
    phase = 0.0;
    note_on = false;
    active = rate > 0 && min >= 1 && max >= min;
    return active;
}
static void deactivate(Ref p) { active = false; note_on = false; }
static bool start(Ref p) { running = active; return running; }
static void stop(Ref p) { running = false; }
static void reset(Ref p) { note_on = false; phase = 0.0; }

static int32_t run(Ref p, const Block *b) {
    if (!running || b->n_out < 1 || b->out->channels != 2) return 0;
    const Events *ev = b->events;
    U idx = 0, count = ev ? ev->size(ev) : 0;
    for (U f = 0; f < b->frames; f++) {
        while (idx < count) {
            const Header *h = ev->get(ev, idx);
            if (!h || h->offset > f) break;
            if (h->space == 0 && h->type == 0) {
                const NoteEvent *ne = (const NoteEvent *)h;
                note_on = true;
                current_key = ne->key;
                velocity = ne->velocity;
                phase = 0.0;
            } else if (h->space == 0 && (h->type == 1 || h->type == 2)) {
                const NoteEvent *ne = (const NoteEvent *)h;
                if (ne->key < 0 || ne->key == current_key) note_on = false;
            } else if (h->space == 0 && h->type == 5) {
                const ParamEvent *pe = (const ParamEvent *)h;
                if (pe->id == 1) gain = pe->value;
            }
            idx++;
        }
        float sample = 0.0f;
        if (note_on) {
            double freq = 440.0 * pow(2.0, (current_key - 69.0) / 12.0);
            sample = (float)(sin(phase * 6.28318530717958647692) * velocity * gain);
            phase += freq / sr;
            if (phase >= 1.0) phase -= 1.0;
        }
        b->out->f32[0][f] = sample;
        b->out->f32[1][f] = sample;
    }
    return 1;
}

static U audio_port_count(Ref p, bool input) { return input ? 0 : 1; }
static bool audio_port_info(Ref p, U index, bool input, AudioPort *port) {
    if (input || index != 0) return false;
    *port = (AudioPort){1, "Main Out", 1, 2, "stereo", 1};
    return true;
}
static U note_port_count(Ref p, bool input) { return input ? 1 : 0; }
static bool note_port_info(Ref p, U index, bool input, NotePort *port) {
    if (!input || index != 0) return false;
    *port = (NotePort){1, 3, 1, "Note In"};
    return true;
}
static U param_count(Ref p) { return 1; }
static bool param_info(Ref p, U index, Param *param) {
    if (index != 0) return false;
    *param = (Param){1, 32, &gain, "Gain", "Amp", 0.0, 1.0, 0.5};
    return true;
}
static bool param_value(Ref p, U id, double *out) {
    if (id != 1) return false;
    *out = gain;
    return true;
}
static bool param_to_text(Ref p, U id, double v, char *buf, U cap) {
    if (id != 1 || cap < 8) return false;
    snprintf(buf, cap, "%.0f%%", v * 100.0);
    return true;
}
static bool text_to_param(Ref p, U id, Text text, double *out) {
    if (id != 1 || !text) return false;
    double pct = 0.0;
    if (sscanf(text, "%lf", &pct) != 1) return false;
    *out = pct / 100.0;
    return *out >= 0.0 && *out <= 1.0;
}
static void param_flush(Ref p, const Events *in, Ref out) {
    if (!in) return;
    U count = in->size(in);
    for (U i = 0; i < count; i++) {
        const Header *h = in->get(in, i);
        if (h && h->space == 0 && h->type == 5) {
            const ParamEvent *pe = (const ParamEvent *)h;
            if (pe->id == 1) gain = pe->value;
        }
    }
}
static bool save_state(Ref p, const Stream *s) {
    return s->transfer(s, &gain, sizeof(gain)) == (int64_t)sizeof(gain);
}
static bool load_state(Ref p, const Stream *s) {
    double v = 0.0;
    if (s->transfer(s, &v, sizeof(v)) != (int64_t)sizeof(v) || v < 0.0 || v > 1.0) return false;
    gain = v;
    return true;
}
static Ref extension(Ref p, Text key) {
    static const struct { U (*count)(Ref, bool); bool (*get)(Ref, U, bool, AudioPort *); }
        aports = {audio_port_count, audio_port_info};
    static const struct { U (*count)(Ref, bool); bool (*get)(Ref, U, bool, NotePort *); }
        nports = {note_port_count, note_port_info};
    static const struct {
        U (*count)(Ref);
        bool (*info)(Ref, U, Param *);
        bool (*value)(Ref, U, double *);
        bool (*to_text)(Ref, U, double, char *, U);
        bool (*from_text)(Ref, U, Text, double *);
        void (*flush)(Ref, const Events *, Ref);
    } params = {param_count, param_info, param_value, param_to_text, text_to_param, param_flush};
    static const struct { bool (*save)(Ref, const Stream *), (*load)(Ref, const Stream *); }
        state = {save_state, load_state};
    if (!strcmp(key, "clap.audio-ports")) return &aports;
    if (!strcmp(key, "clap.note-ports")) return &nports;
    if (!strcmp(key, "clap.params")) return &params;
    if (!strcmp(key, "clap.state")) return &state;
    return NULL;
}
static Ref create(Ref factory, Ref host, Text id) {
    static const struct {
        const Descriptor *desc;
        Ref data;
        bool (*init)(Ref);
        void (*destroy)(Ref);
        bool (*activate)(Ref, double, U, U);
        void (*deactivate)(Ref);
        bool (*start)(Ref);
        void (*stop)(Ref), (*reset)(Ref);
        int32_t (*run)(Ref, const Block *);
        Ref (*extension)(Ref, Text);
        void (*callback)(Ref);
    } plugin = {&desc, NULL, init, noop, activate, deactivate, start, stop, reset, run, extension, noop};
    return host && !strcmp(id, desc.id) ? &plugin : NULL;
}
static Ref descriptor(Ref factory, U i) { return i ? NULL : &desc; }
static Ref factory(Text id) {
    static const struct { U (*count)(Ref); Ref (*descriptor)(Ref, U), (*create)(Ref, Ref, Text); }
        table = {param_count, descriptor, create};
    return !strcmp(id, "clap.plugin-factory") ? &table : NULL;
}
static bool begin(Text path) { return path != NULL; }
static void end(void) {}
EXPORT const struct {
    Version api;
    bool (*init)(Text);
    void (*deinit)(void);
    Ref (*factory)(Text);
} clap_entry = {{1,2,0}, begin, end, factory};
