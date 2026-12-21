/* Tiny native CLAP fixture with gain changes and chunked state I/O.
   No external SDK needed. Build as a shared C11 module named gain.clap.
   ABI reference: https://github.com/free-audio/clap/tree/main/include/clap */
#include <stdbool.h>
#ifdef TEST_WORKER_OUTPUT
#include <stdio.h>
#endif
#include <stdint.h>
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
static const Text features[] = {"audio-effect", "stereo", NULL};
static const Descriptor desc = {{1,2,0}, "org.philoop.gain", "Test gain", "Philoop",
                                "", "", "", "1.0", "Stateful gain fixture", features};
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
} Port;
typedef struct {
    U size, offset;
    uint16_t space, type;
    U flags, id;
    Ref cookie;
    int32_t note;
    int16_t port, channel, key;
    double value;
} Event;
typedef struct {
    float **f32;
    double **f64;
    U channels, latency;
    uint64_t constant_mask;
} Audio;
typedef struct {
    Ref data;
    U (*size)(Ref);
    const Event *(*get)(Ref,U);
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

/* One instance per test worker. */
static double gain;
static bool active, running;
static int64_t cursor;
static bool init(Ref p) { gain=1; active=running=false; return true; }
static void noop(Ref p) {}
static bool activate(Ref p, double rate, U min, U max) {
    cursor=0;
    active=rate>0 && min==1 && max>=1;
    return active;
}
static void deactivate(Ref p) { active=false; }
static bool start(Ref p) { running=active; return running; }
static void stop(Ref p) { running=false; }
static int32_t run(Ref p, const Block *b) {
#ifdef TEST_WORKER_OUTPUT
    puts("plugin output");
    fflush(stdout);
#endif
#ifdef TEST_WORKER_DEATH
    _Exit(86);
#endif
    if (!running || cursor!=b->clock || b->n_in!=1 || b->n_out!=1 ||
        b->in->channels!=2 || b->out->channels!=2 || !b->outgoing) return 0;
#ifdef TEST_SONG_CLOCK
    /* Emit the host transport as stereo samples. The test changes tempo
       inside a nominal 512-frame block, after 19200 samples. */
    typedef struct {
        U size, offset;
        uint16_t space, type;
        U header_flags, flags;
        int64_t beats, seconds;
        double tempo, increment;
        int64_t loops[4], bar;
        int32_t number;
        uint16_t numerator, denominator;
    } Clock;
    const Clock *t=b->transport;
    if (!t || t->size!=sizeof(Clock)) return 0;
    for (U f=0; f<b->frames; ++f) {
        b->out->f32[0][f]=(float)(t->tempo/256.);
        b->out->f32[1][f]=(float)t->numerator/t->denominator;
    }
    cursor+=b->frames;
    return 1;
#endif
    const Events *events=b->events;
    U i=0, count=events->size(events);
    for (U f=0; f<b->frames; f++) {
        while (i<count) {
            const Event *event=events->get(events,i);
            if (!event || event->size!=sizeof(Event) || event->type!=5 ||
                event->space!=0 || event->id!=41 || event->cookie!=&gain ||
                event->note!=-1 || event->key!=-1 || event->channel!=-1 ||
                event->port!=-1 || event->offset<f) return 0;
            if (event->offset!=f) break;
            gain=event->value;
            i++;
        }
        for (U c=0; c<2; c++) b->out->f32[c][f]=(float)(b->in->f32[c][f]*gain);
    }
    cursor+=b->frames;
    return i==count ? 1 : 0;
}
static U one(Ref p) { return 1; }
static U port_count(Ref p, bool input) { return 1; }
static bool port_info(Ref p, U index, bool input, Port *port) {
    *port=(Port){1,"Main",1,2,"stereo",1};
    return !index;
}
static bool param_info(Ref p, U index, Param *param) {
    *param=(Param){41,32,&gain,"Gain","Mix",0,2,1};
    return !index;
}
static bool value(Ref p, U id, double *out) { *out=gain; return id==41; }
static bool save(Ref p, const Stream *s) {
    return !active && s->transfer(s,&gain,3)==3 &&
           s->transfer(s,(char*)&gain+3,sizeof(gain)-3)==sizeof(gain)-3;
}
static bool load(Ref p, const Stream *s) {
    double v;
    if (active || s->transfer(s,&v,sizeof(v))!=sizeof(v) || v<0 || v>2) return false;
    gain=v;
    return true;
}
static Ref extension(Ref p, Text key) {
    static const struct { U (*count)(Ref,bool); bool (*get)(Ref,U,bool,Port*); }
        ports={port_count,port_info};
    static const struct {
        U (*count)(Ref);
        bool (*info)(Ref,U,Param*);
        bool (*value)(Ref,U,double*);
        Ref unused[3];
    } params={one,param_info,value,{NULL}};
    static const struct { bool (*save)(Ref,const Stream*), (*load)(Ref,const Stream*); }
        state={save,load};
    if (!strcmp(key,"clap.audio-ports")) return &ports;
    if (!strcmp(key,"clap.params")) return &params;
    if (!strcmp(key,"clap.state")) return &state;
    return NULL;
}
static Ref create(Ref factory, Ref host, Text id) {
    static const struct {
        const Descriptor *desc;
        Ref data;
        bool (*init)(Ref);
        void (*destroy)(Ref);
        bool (*activate)(Ref,double,U,U);
        void (*deactivate)(Ref);
        bool (*start)(Ref);
        void (*stop)(Ref), (*reset)(Ref);
        int32_t (*run)(Ref,const Block*);
        Ref (*extension)(Ref,Text);
        void (*callback)(Ref);
    } plugin={&desc,NULL,init,noop,activate,deactivate,start,stop,noop,run,extension,noop};
    return host && !strcmp(id,desc.id) ? &plugin : NULL;
}
static Ref descriptor(Ref factory, U i) { return i ? NULL : &desc; }
static Ref factory(Text id) {
    static const struct { U (*count)(Ref); Ref (*descriptor)(Ref,U), (*create)(Ref,Ref,Text); }
        table={one,descriptor,create};
    return !strcmp(id,"clap.plugin-factory") ? &table : NULL;
}
static bool begin(Text path) { return path!=NULL; }
static void end(void) {}
EXPORT const struct {
    Version api;
    bool (*init)(Text);
    void (*deinit)(void);
    Ref (*factory)(Text);
} clap_entry={{1,2,0},begin,end,factory};
