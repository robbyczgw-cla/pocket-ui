/* A core that behaves like PPSSPP's libretro build (1.20.4 and 2.0.2) where the player could hurt it: its machine boots
   and runs on a thread of its own. Built with -shared -fPIC -lpthread as ppsspp_libretro.so.

   BOOT    frames come, but there is no game yet. A state it is handed now is kept for later, with a yes.
   START   the thread was told to run and hasn't yet. Asked for a size, or unloaded, the real one hangs or crashes.
   RUN     the guest counter moves and fresh sound comes.
   PARK    a size query stopped it. Frames repeat the last picture; only a save or a load starts it again.

   Every entry is counted. One that comes after the core ended itself (environment 7) counts as `late`, one that the real
   core wouldn't survive as `faults`. Nothing here waits for the thread to make up for such a call. Switches and counters
   belong to the loaded file and outlast an instance of the core. */
#include <pthread.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <time.h>

#define PLACEHOLDER ((size_t)128 << 20)
#define W 48
#define H 27

typedef bool (*env_t)(unsigned, void *);
typedef void (*video_t)(const void *, unsigned, unsigned, size_t);
typedef size_t (*batch_t)(const int16_t *, size_t);
struct info { const char *name, *version, *exts; bool need_fullpath, block_extract; };
struct av { unsigned bw, bh, mw, mh; float aspect; double fps, rate; };
struct header { char magic[4]; uint32_t guest; uint64_t length; };
struct hw { unsigned type; void (*reset)(void); void *framebuffer, *address; bool depth, stencil, bottom_left; unsigned major, minor; bool cache; void (*destroy)(void); bool debug; };

static env_t env;
static video_t video;
static batch_t batch;

/* ---- What a test sets ---- */
static int boot_runs = 30, start_runs, old_sound = 64, asks_early, never_asks, no_graphics, no_sound, gives_nothing, takes_zeros, refuses, drops,
    load_fails, gl, end_at = -1, end_nth, end_thread, hangs, no_picture;
static size_t measured = (size_t)2 << 20, sram_size;
static uint8_t sram[64];
/* Runs until the game is there; runs a woken thread takes to start. */
void psp_boot_runs(int n) { boot_runs = n; }
void psp_start_runs(int n) { start_runs = n; }
/* Frames of old sound that lie in the buffer when the thread is woken, 0: an empty first fetch. */
void psp_old_sound(int n) { old_sound = n; }
/* It asks for changed options from its first run on, or never. */
void psp_asks_early(int on) { asks_early = on; }
void psp_never_asks(int on) { never_asks = on; }
void psp_no_graphics(int on) { no_graphics = on; }
void psp_no_sound(int on) { no_sound = on; }
void psp_no_picture(int on) { no_picture = on; }
void psp_gives_nothing(int on) { gives_nothing = on; }
void psp_takes_zeros(int on) { takes_zeros = on; }
/* Refuses a state after part of it is in place. */
void psp_refuses(int on) { refuses = on; }
/* Says yes to a state and never runs on from it. */
void psp_drops(int on) { drops = on; }
/* 1: a game that doesn't load, 2: the same after it asked for Vulkan. Its loader goes on. */
void psp_load_fails(int how) { load_fails = how; }
void psp_gl(int on) { gl = on; }
void psp_state_size(size_t n) { measured = n; }
void psp_sram(size_t n) { sram_size = n; }
/* A frame that never comes back. */
void psp_hangs(int on) { hangs = on; }

enum entry { INIT, LOAD, AV, RUN_ENTRY, SIZE, SAVE, UNSAVE, MEMORY, CHEAT, RESET, UNLOAD, DEINIT, PLUG, CONTEXT, DESTROY, ENTRIES };
/* It ends itself (environment 7) in the nth call of that entry from now on; `thread`: another thread of it says so. */
void psp_ends(int entry, int nth, int thread) { end_at = entry; end_nth = nth; end_thread = thread; }

/* ---- What a test reads ---- */
static unsigned calls[ENTRIES], late, faults, wakes, dirty, instances, first_load, given;
static size_t short_by, last_len;
unsigned psp_calls(int entry) { return calls[entry]; }
unsigned psp_late(void) { return late; }
unsigned psp_faults(void) { return faults; }
unsigned psp_wakes(void) { return wakes; }
/* States whose bytes after their own end weren't zeros. */
unsigned psp_dirty(void) { return dirty; }
unsigned psp_instances(void) { return instances; }
/* The run of this instance after which it was first handed a state. */
unsigned psp_first_load(void) { return first_load; }
/* Bytes this core would have written or read past the end of a buffer it was given. */
size_t psp_short_by(void) { return short_by; }
size_t psp_last_len(void) { return last_len; }

/* ---- The machine ---- */
enum { OFF, BOOT, START, RUN, PARK };
static int phase = OFF, wait_runs, over;
static unsigned runs;
static size_t lying;
static uint32_t guest, kept;
static bool has_kept;
static volatile int stop_thread;
static pthread_t machine;
static volatile unsigned ticks;
uint32_t psp_guest(void) { return guest; }
int psp_phase(void) { return phase; }
unsigned ticks_seen(void) { return ticks; }

/* Code of this library runs on it as long as the machine exists: closed under it, the process crashes. */
static void *run_machine(void *unused) {
    (void)unused;
    while (!stop_thread) {
        struct timespec t = { 0, 1000000 };
        ticks++;
        nanosleep(&t, NULL);
    }
    return NULL;
}

static void *say_end(void *unused) {
    env(7, NULL);
    return unused;
}

/* False: the core is over, and this call does nothing. */
static bool enter(enum entry e) {
    calls[e]++;
    if (over) {
        late++;
        return false;
    }
    if (e == (enum entry)end_at && --end_nth <= 0) {
        end_at = -1;
        over = 1;
        if (end_thread) {
            pthread_t t;
            pthread_create(&t, NULL, say_end, NULL);
            pthread_join(t, NULL);
        } else say_end(NULL);
        return false;
    }
    return true;
}

static void wake(void) {
    phase = START;
    wait_runs = start_runs;
    lying = (size_t)old_sound;
}

static void context_reset(void) {
    if (calls[CONTEXT]) faults++;
    enter(CONTEXT);
}
static void context_destroy(void) { enter(DESTROY); }

void retro_set_environment(env_t f) { env = f; }
void retro_set_video_refresh(video_t f) { video = f; }
void retro_set_audio_sample(void *f) { (void)f; }
void retro_set_audio_sample_batch(batch_t f) { batch = f; }
void retro_set_input_poll(void *f) { (void)f; }
void retro_set_input_state(void *f) { (void)f; }
void retro_set_controller_port_device(unsigned port, unsigned device) { (void)port; (void)device; enter(PLUG); }
void retro_init(void) {
    phase = OFF;
    over = 0;
    runs = first_load = 0;
    guest = 0;
    has_kept = false;
    memset(sram, 0, sizeof sram);
    enter(INIT);
}
void retro_deinit(void) { enter(DEINIT); }
void retro_get_system_info(struct info *i) {
    memset(i, 0, sizeof *i);
    i->name = "PPSSPP"; i->version = "v2.0.2"; i->exts = "iso|cso|pbp"; i->need_fullpath = true;
    if (over) late++;
}
void retro_get_system_av_info(struct av *a) {
    memset(a, 0, sizeof *a);
    a->bw = a->mw = W; a->bh = a->mh = H; a->fps = 60; a->rate = 48000;
    enter(AV);
}

static bool ask_for(unsigned type) {
    static struct hw hw;
    memset(&hw, 0, sizeof hw);
    hw.type = type; hw.reset = context_reset; hw.destroy = context_destroy; hw.major = 3; hw.depth = true;
    return env(14, &hw);
}

bool retro_load_game(const void *game) {
    (void)game;
    if (!enter(LOAD)) return true;
    instances++;
    stop_thread = 0;
    pthread_create(&machine, NULL, run_machine, NULL);
    if (load_fails) {
        if (load_fails == 2) ask_for(6);
        return false;
    }
    if (gl) ask_for(4);
    phase = BOOT;
    lying = 0;
    return true;
}
void retro_unload_game(void) {
    if (!enter(UNLOAD)) return;
    if (phase != RUN) { faults++; return; }
    stop_thread = 1;
    pthread_join(machine, NULL);
    phase = OFF;
}
/* Tears the console down under its running thread. */
void retro_reset(void) { enter(RESET); faults++; }

void retro_run(void) {
    static uint16_t pixels[W * H];
    static int16_t sound[2 * 1024];
    bool changed = false;
    while (hangs) { struct timespec t = { 0, 1000000 }; nanosleep(&t, NULL); }
    if (!enter(RUN_ENTRY)) return;
    runs++;
    if (!never_asks && (asks_early || phase != BOOT)) env(17, &changed);
    if (phase == BOOT && runs >= (unsigned)boot_runs) { phase = START; wait_runs = start_runs; }
    else if (phase == START && !(drops && has_kept) && wait_runs-- <= 0) {
        phase = RUN;
        if (has_kept) guest = kept;
        has_kept = false;
    }
    size_t frames = lying;
    lying = 0;
    int16_t mark = -1;
    if (phase == RUN) {
        guest++;
        if (!no_sound && !frames) { frames = 800; mark = (int16_t)(guest % 30000 + 1); }
    }
    if (frames > 1024) frames = 1024;
    for (size_t i = 0; i < 2 * frames; i++) sound[i] = mark;
    batch(sound, frames);
    if (no_picture) return;
    pixels[0] = (uint16_t)guest;
    if (gl) video((void *)-1, W, H, 0);
    else video(pixels, W, H, W * 2);
}

size_t retro_serialize_size(void) {
    if (!enter(SIZE)) return 0;
    if (phase != RUN) faults++;
    else phase = PARK;
    return no_graphics ? PLACEHOLDER : measured;
}
bool retro_serialize(void *data, size_t n) {
    if (!enter(SAVE)) return false;
    if (phase != RUN && phase != PARK) { faults++; return false; }
    wake();
    if (no_graphics || gives_nothing) return false;
    if (n < measured) { short_by += measured - n; return false; }
    struct header h = { { 'P', 'S', 'P', 'S' }, guest, measured };
    memset(data, 7, measured);
    memcpy(data, &h, sizeof h);
    return true;
}
bool retro_unserialize(const void *data, size_t n) {
    struct header h;
    bool zeros = true;
    if (!enter(UNSAVE)) return false;
    if (phase != RUN && phase != PARK) faults++;
    memcpy(&h, data, sizeof h);
    for (size_t i = 0; i < sizeof h && zeros; i++) zeros = ((const char *)data)[i] == 0;
    if (zeros) {
        wakes++;
        wake();
        return takes_zeros;
    }
    given++;
    last_len = n;
    if (!first_load) first_load = runs;
    size_t needs = no_graphics ? PLACEHOLDER : measured;
    if (n < needs) short_by += needs - n;
    for (size_t i = h.length; i < n; i++)
        if (((const char *)data)[i]) { dirty++; break; }
    wake();
    if (memcmp(h.magic, "PSPS", 4)) return false;
    if (sram_size) sram[0] = (uint8_t)h.guest;
    if (refuses) return false;
    kept = h.guest;
    has_kept = true;
    return true;
}
unsigned psp_loads(void) { return given; }
void retro_cheat_reset(void) { enter(CHEAT); }
void retro_cheat_set(unsigned i, bool on, const char *code) { (void)i; (void)on; (void)code; enter(CHEAT); }
void *retro_get_memory_data(unsigned id) { return enter(MEMORY) && id == 0 && sram_size ? sram : NULL; }
size_t retro_get_memory_size(unsigned id) { return !over && id == 0 ? sram_size : 0; }
