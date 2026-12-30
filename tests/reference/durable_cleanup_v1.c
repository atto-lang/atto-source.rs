/* REFERENCE_ONLY: versioned fixed-storage scalar cleanup ABI, not attoc output. */
typedef unsigned u32;
typedef unsigned long long u64;
_Static_assert(sizeof(u32)==4 && sizeof(u64)==8,"Wasm scalar widths");
enum { FREE, RUNNING, PARKED, DRAINING, TERMINAL };
enum { NORMAL=1, CANCEL=2, FAILURE=3 };
enum { CAP=3, CONTEXTS=2, MAX_GEN=0x00ffffffu };
typedef struct { u32 site; u32 active; u64 value; } Record;
typedef struct {
    u32 generation,phase,count,pinned,pin_used,cause,steps;
    u64 result,trace;
    Record records[CAP];
} Frame;
static Frame frames[CONTEXTS];
static Frame* lookup(u32 h) {
    u32 index=h&255u, gen=h>>8;
    if(!index||index>CONTEXTS||!gen) return 0;
    Frame* f=&frames[index-1];
    return f->phase!=FREE&&f->generation==gen?f:0;
}
u32 dc_admit(u32 index) {
    if(index>=CONTEXTS) return 0;
    Frame* f=&frames[index];
    if(f->phase!=FREE||f->generation==MAX_GEN) return 0;
    ++f->generation; f->phase=RUNNING;
    return (f->generation<<8)|(index+1);
}
u32 dc_register(u32 h,u32 site,u64 value) {
    Frame* f=lookup(h);
    if(!f||f->phase!=RUNNING||f->count==CAP||!site||site>3) return 0;
    for(u32 i=0;i<f->count;++i) if(f->records[i].site==site) return 0;
    Record* r=&f->records[f->count]; r->site=site;r->value=value;r->active=1;
    ++f->count;return 1;
}
u32 dc_park(u32 h) {Frame* f=lookup(h);if(!f||f->phase!=RUNNING)return 0;f->phase=PARKED;return 1;}
u32 dc_resume(u32 h) {Frame* f=lookup(h);if(!f||f->phase!=PARKED)return 0;f->phase=RUNNING;return 1;}
u32 dc_pin(u32 h) {Frame* f=lookup(h);if(!f||f->pin_used||(f->phase!=RUNNING&&f->phase!=PARKED))return 0;f->pin_used=f->pinned=1;return 1;}
u32 dc_unpin(u32 h) {Frame* f=lookup(h);if(!f||!f->pinned)return 0;f->pinned=0;return 1;}
u32 dc_begin(u32 h,u32 cause,u64 result) {
    Frame* f=lookup(h);
    if(!f||cause<NORMAL||cause>FAILURE||(f->phase!=RUNNING&&!(f->phase==PARKED&&cause==CANCEL)))return 0;
    f->cause=cause;f->result=cause==NORMAL?result:0;f->phase=DRAINING;return 1;
}
/* One compiler-selected scalar callback per step, represented here by trace accumulation.
   No host callback or arbitrary handler execution in this profile. */
u32 dc_step(u32 h) {
    Frame* f=lookup(h);if(!f||f->phase!=DRAINING)return 0;
    if(!f->count){f->phase=TERMINAL;return 2;}
    Record* r=&f->records[f->count-1];if(!r->active)return 0;
    r->active=0; /* consume before callback */
    f->trace=f->trace*257u+r->value; ++f->steps;
    r->site=0;r->value=0;--f->count;return 1;
}
u32 dc_phase(u32 h){Frame* f=lookup(h);return f?f->phase:FREE;}
u32 dc_cause(u32 h){Frame* f=lookup(h);return f&&f->phase==TERMINAL?f->cause:0;}
u64 dc_result(u32 h){Frame* f=lookup(h);return f&&f->phase==TERMINAL?f->result:0;}
u64 dc_trace(u32 h){Frame* f=lookup(h);return f&&f->phase==TERMINAL?f->trace:0;}
u32 dc_steps(u32 h){Frame* f=lookup(h);return f&&f->phase==TERMINAL?f->steps:0;}
u32 dc_release(u32 h){
    Frame* f=lookup(h);if(!f||f->phase!=TERMINAL||f->count||f->pinned)return 0;
    f->pin_used=f->cause=f->steps=0;f->result=f->trace=0;f->phase=FREE;return 1;
}
/* Trusted reference harness introspection, not a proposed guest export. */
u32 dc_storage(void){return (u32)(unsigned long)frames;}
u32 dc_storagebytes(void){return (u32)sizeof(frames);}
