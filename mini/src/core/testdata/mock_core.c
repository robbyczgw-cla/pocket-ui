/* A tiny libretro core for the built-in player's tests (mini/src/core/tests.rs), built by the tests with the host's
 * C compiler. What it does depends on the game's first byte:
 *   'R' RGB565 160 x 144, 'X' XRGB8888 320 x 240, 'F' 0RGB1555 (the default format) 256 x 224,
 *   'H' asks for OpenGL (SET_HW_RENDER) and fails the game when refused,
 *   'h' asks for OpenGL and plays anyway in RGB565 when refused.
 * The picture: pixel (x, y) holds a colour made of x, y and the game's counter (pattern() below; the tests compute the
 * same). Each frame: the counter goes up by 1 while A is held and by 16 while B is held, the battery save's first four
 * bytes hold the counter, and the sound is 800 stereo frames: left +1000, right -1000 (at 48000 Hz, 60 fps).
 * Its state: the counter and the frame number. The option "mock_speed" ("Speed; slow|fast") is read at load and put
 * into the battery save's byte 8 ('s' or 'f').
 * The game's third byte, when there is one, is a set of misbehaviours for the player's guards:
 *   1  a state starting with ff ff ff ff is refused after it scribbled over the battery memory (0xee) and the counter,
 *   2  asks for the log interface at load: the battery save's byte 10 is 1 when given, 0 when refused,
 *   4  asks for OpenGL while the controller is plugged in (after the game loaded),
 *   8  asks for OpenGL in its fourth frame,
 *   16 never gives a picture,
 *   32 its state carries the battery memory too (as real cores' do),
 *   64 every state is refused after it scribbled over the battery memory and the counter.
 * The fourth byte, more of them:
 *   1  no battery memory until the third frame,
 *   2  the battery memory grows from 64 to 96 bytes in the third frame,
 *   4  every second state load is refused after it scribbled (a state it took a moment ago, refused now),
 *   8  a battery memory of 3 MiB. */
#include <stdint.h>
#include <stdbool.h>
#include <stddef.h>
#include <string.h>
#include <stdlib.h>
#include <stdio.h>

#define RETRO_ENVIRONMENT_SET_PIXEL_FORMAT 10
#define RETRO_ENVIRONMENT_SET_HW_RENDER 14
#define RETRO_ENVIRONMENT_GET_VARIABLE 15
#define RETRO_ENVIRONMENT_SET_VARIABLES 16
#define RETRO_ENVIRONMENT_GET_LOG_INTERFACE 27
#define RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY 31

struct retro_system_info { const char *library_name, *library_version, *valid_extensions; bool need_fullpath, block_extract; };
struct retro_game_geometry { unsigned base_width, base_height, max_width, max_height; float aspect_ratio; };
struct retro_system_timing { double fps, sample_rate; };
struct retro_system_av_info { struct retro_game_geometry geometry; struct retro_system_timing timing; };
struct retro_game_info { const char *path; const void *data; size_t size; const char *meta; };
struct retro_variable { const char *key, *value; };

typedef bool (*env_t)(unsigned, void *);
typedef void (*video_t)(const void *, unsigned, unsigned, size_t);
typedef void (*sample_t)(int16_t, int16_t);
typedef size_t (*batch_t)(const int16_t *, size_t);
typedef void (*poll_t)(void);
typedef int16_t (*state_t)(unsigned, unsigned, unsigned, unsigned);

static env_t env; static video_t video; static batch_t batch; static poll_t poll; static state_t input;
static unsigned fmt = 0, W = 256, H = 224, flags = 0, flags2 = 0, unser_calls = 0;
static size_t sram_len = 64;
static uint32_t counter, frame;
static uint8_t sram[3 << 20], rtc[8];
static uint8_t pixels[320 * 240 * 4];
static int16_t pcm[800 * 2];

unsigned retro_api_version(void) { return 1; }
void retro_set_environment(env_t e) {
    static const struct retro_variable vars[] = { { "mock_speed", "Speed; slow|fast" }, { NULL, NULL } };
    env = e;
    env(RETRO_ENVIRONMENT_SET_VARIABLES, (void *)vars);
}
void retro_set_video_refresh(video_t v) { video = v; }
void retro_set_audio_sample(sample_t s) { (void)s; }
void retro_set_audio_sample_batch(batch_t b) { batch = b; }
void retro_set_input_poll(poll_t p) { poll = p; }
void retro_set_input_state(state_t s) { input = s; }
void retro_set_controller_port_device(unsigned p, unsigned d) {
    (void)p; (void)d;
    if (flags & 4) { char hw[64] = {0}; env(RETRO_ENVIRONMENT_SET_HW_RENDER, hw); }
}
void retro_init(void) { counter = 0; frame = 0; memset(sram, 0, sizeof sram); memset(rtc, 0, sizeof rtc); }
#define SRAM_IN_STATE 64
void retro_deinit(void) {}
void retro_get_system_info(struct retro_system_info *i) {
    i->library_name = "Mock Core"; i->library_version = "1.0"; i->valid_extensions = "bin|rom";
    i->need_fullpath = getenv("MOCK_FULLPATH") != NULL; i->block_extract = false;
}
void retro_get_system_av_info(struct retro_system_av_info *i) {
    i->geometry.base_width = W; i->geometry.base_height = H; i->geometry.max_width = 320; i->geometry.max_height = 240;
    i->geometry.aspect_ratio = (float)W / (float)H; i->timing.fps = 60.0; i->timing.sample_rate = 48000.0;
}

/* The colour of pixel (x, y), as 8-bit r, g, b before it goes into the format. */
static void pattern(unsigned x, unsigned y, unsigned *r, unsigned *g, unsigned *b) {
    if (flags2 & 16) {
        /* Four tiny landscapes for distinguishing restored frames. */
        static const unsigned palettes[][6] = {
            {0xf6b464,0xffedb5,0xd66d49,0x96405c,0x532849,0x321f36},
            {0x4ab7c8,0xfdf6cf,0x5395ac,0x336891,0x234369,0x202c4c},
            {0x94d4ce,0xfff4cc,0x64b29a,0x458378,0x255365,0x193449},
            {0xdf95a0,0xffdc8c,0xbd6686,0x8e5983,0x504466,0x272943}
        };
        int i = counter / 42 % 4, u = x*128/W, v = y*96/H;
        int dx = u-28-i*19, dy = v-27, z = 0;
        if (dx*dx + dy*dy < 121) z=1;
        if (v>54-abs((u+17*i)%50-25)) z=2;
        if (v>63-abs((u+9*i)%38-19)) z=3;
        if (v>59) z=4;
        if (v>61 && ((u+v*37)%33)<11 && v%4==0) z=(abs(dx)<13 ? 1:3);
        if (v>85-u/12 || v>70+u/3) z=5;
        for (int j=0;j<5;j++) {
            int tx=u-(j<2?6+j*10:82+j*8), ty=v-46-j*2;
            if (ty>=0 && ty<34 && (abs(tx)<=ty/5 || (ty>8 && abs(tx)<=(ty-8)/3) || abs(tx)<2)) z=5;
        }
        unsigned rgb=palettes[i][z];
        *r=rgb>>16; *g=(rgb>>8)&255; *b=rgb&255;
        return;
    }
    *r = (x * 8 + counter) & 0xff; *g = (y * 8) & 0xff; *b = ((x ^ y) * 4) & 0xff;
}

static bool load(const uint8_t *d, size_t n) {
    if (n == 0) return false;
    char k = (char)d[0];
    if (k == 'H' || k == 'h') {
        char hw[64] = {0};
        if (!env(RETRO_ENVIRONMENT_SET_HW_RENDER, hw) && k == 'H') return false;
        k = 'R';
    }
    if (k == 'R') { fmt = 2; W = 160; H = 144; }
    else if (k == 'X') { fmt = 1; W = 320; H = 240; }
    else { fmt = 0; W = 256; H = 224; }
    if (fmt != 0 && !env(RETRO_ENVIRONMENT_SET_PIXEL_FORMAT, &fmt)) return false;
    counter = n > 1 ? d[1] : 0;
    flags = n > 2 ? d[2] : 0;
    flags2 = n > 3 ? d[3] : 0;
    unser_calls = 0;
    sram_len = (flags2 & 8) ? sizeof sram : 64;
    if (flags & 2) { void *cb[1] = {0}; sram[10] = env(RETRO_ENVIRONMENT_GET_LOG_INTERFACE, cb) ? 1 : 0; }
    struct retro_variable v = { "mock_speed", NULL };
    if (env(RETRO_ENVIRONMENT_GET_VARIABLE, &v) && v.value) sram[8] = (uint8_t)v.value[0];
    struct retro_variable drc = { "gpsp_drc", NULL };
    if (env(RETRO_ENVIRONMENT_GET_VARIABLE, &drc) && drc.value) sram[9] = (uint8_t)drc.value[0];
    return true;
}

bool retro_load_game(const struct retro_game_info *g) {
    if (!g) return false;
    if (g->data) return load(g->data, g->size);
    /* need_fullpath: read the file ourselves. */
    static uint8_t buf[16];
    FILE *f = fopen(g->path, "rb");
    if (!f) return false;
    size_t n = fread(buf, 1, sizeof buf, f);
    fclose(f);
    return load(buf, n);
}
void retro_unload_game(void) {}
void retro_reset(void) { counter = 0; frame = 0; }

void retro_run(void) {
    poll();
    if (input(0, 1, 0, 8)) counter += 1;   /* A */
    if (input(0, 1, 0, 0)) counter += 16;  /* B */
    frame++;
    if ((flags & 8) && frame == 4) { char hw[64] = {0}; env(RETRO_ENVIRONMENT_SET_HW_RENDER, hw); }
    if ((flags2 & 2) && frame == 3) sram_len = 96;
    memcpy(sram, &counter, 4);
    rtc[0] = 1;
    unsigned bpp = fmt == 1 ? 4 : 2;
    for (unsigned y = 0; y < H; y++)
        for (unsigned x = 0; x < W; x++) {
            unsigned r, g, b; pattern(x, y, &r, &g, &b);
            uint8_t *p = pixels + (y * W + x) * bpp;
            if (fmt == 1) { uint32_t v = 0xff000000u | r << 16 | g << 8 | b; memcpy(p, &v, 4); }
            else if (fmt == 2) { uint16_t v = (uint16_t)((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)); memcpy(p, &v, 2); }
            else { uint16_t v = (uint16_t)((r >> 3) << 10 | (g >> 3) << 5 | (b >> 3)); memcpy(p, &v, 2); }
        }
    if (!(flags & 16)) video(pixels, W, H, W * bpp);
    for (int i = 0; i < 800; i++) { pcm[i * 2] = 1000; pcm[i * 2 + 1] = -1000; }
    batch(pcm, 800);
}

size_t retro_serialize_size(void) { return (flags & 32) ? 8 + SRAM_IN_STATE : 8; }
bool retro_serialize(void *d, size_t n) {
    if (n < retro_serialize_size()) return false;
    memcpy(d, &counter, 4); memcpy((char *)d + 4, &frame, 4);
    if (flags & 32) memcpy((char *)d + 8, sram, SRAM_IN_STATE);
    return true;
}
bool retro_unserialize(const void *d, size_t n) {
    static const uint8_t bad[4] = { 0xff, 0xff, 0xff, 0xff };
    unser_calls++;
    if ((flags & 64) || ((flags & 1) && n >= 4 && memcmp(d, bad, 4) == 0) || ((flags2 & 4) && unser_calls % 2 == 0)) {
        memset(sram, 0xee, sram_len); counter = 0xeeee;
        return false;
    }
    if (n < retro_serialize_size()) return false;
    memcpy(&counter, d, 4); memcpy(&frame, (const char *)d + 4, 4);
    if (flags & 32) memcpy(sram, (const char *)d + 8, SRAM_IN_STATE);
    return true;
}
void *retro_get_memory_data(unsigned id) { return id == 0 ? (void *)sram : id == 1 ? (void *)rtc : NULL; }
size_t retro_get_memory_size(unsigned id) {
    if (id == 0) return ((flags2 & 1) && frame < 3) ? 0 : sram_len;
    return id == 1 ? sizeof rtc : 0;
}
void retro_cheat_reset(void) {}
void retro_cheat_set(unsigned i, bool e, const char *c) { (void)i; (void)e; (void)c; }
bool retro_load_game_special(unsigned t, const struct retro_game_info *i, size_t n) { (void)t; (void)i; (void)n; return false; }
unsigned retro_get_region(void) { return 0; }
