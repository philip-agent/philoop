// Minimal Faust C architecture. Match writable UI zones by exact label.
typedef struct { void *metaInterface; void (*declare)(void*,const char*,const char*); } MetaGlue;
typedef void (*Group)(void*,const char*);
typedef void (*Button)(void*,const char*,float*);
typedef void (*Slider)(void*,const char*,float*,float,float,float,float);
typedef struct {
    void *uiInterface;
    Group openVerticalBox, openHorizontalBox, openTabBox;
    void (*closeBox)(void*);
    Button addButton, addCheckButton;
    Slider addHorizontalSlider, addVerticalSlider, addNumEntry;
    void (*declare)(void*,float*,const char*,const char*);
} UIGlue;
#include "dsp.h"
static mydsp dsp;
static float *zones[32];
static int invalid;
static void group(void *x,const char *label) {}
static void close_group(void *x) {}
static void declare(void *x,float *zone,const char *k,const char *v) {}
static void bind(void *x,const char *label,float *zone) {
    for (int i=0;i<COUNT;i++) {
        const char *a=names[i], *b=label;
        while (*a && *a==*b) { ++a; ++b; }
        if (*a==*b && !zones[i]) { zones[i]=zone; return; }
    }
    invalid=1;
}
static void slider(void *x,const char *label,float *zone,float init,float min,float max,float step) {
    bind(x,label,zone);
}
static int setup(int rate) {
    if (getNumInputsmydsp(&dsp)!=INPUTS || getNumOutputsmydsp(&dsp)!=2) return 0;
    initmydsp(&dsp,rate);
    UIGlue ui={0,group,group,group,close_group,bind,bind,slider,slider,slider,declare};
    buildUserInterfacemydsp(&dsp,&ui);
    for (int i=0;i<COUNT;i++) if (!zones[i]) return 0;
    return !invalid;
}
static void tick(float rate,const float *knobs,float *left,float *right) {
    for (int i=0;i<COUNT;i++) *zones[i]=knobs[i];
    float l=*left,r=*right;
    float *in[]={&l,&r},*out[]={left,right};
    computemydsp(&dsp,1,in,out);
}
