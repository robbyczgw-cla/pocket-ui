/* A 3D core whose every picture is told apart, and which notices a frontend that leaves GL changed. The folder $STUB has:
 *   say   what to do: "<w> <h> <largest w> <largest h> <draw 0|1>", read before each frame; 0 repeats the last picture
 *   at    the number of the last picture drawn, four bytes
 *   dirty the first GL state that wasn't as the core had left it
 * A picture's quarters: red, its number (low byte as red, high byte as green, blue 128) / blue, green. */
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#define WIDTH 160
#define HEIGHT 120
#define FPS 60.0
#define RATE 48000.0
#define NO_SRAM
#define retro_load_game stub_load
#define retro_run stub_run
#include "stub-core.c"
#undef retro_load_game
#undef retro_run

typedef void (*reset_fn)(void);
typedef uintptr_t (*fb_fn)(void);
typedef void *(*proc_fn)(const char *);
static struct hw { unsigned type; reset_fn reset; fb_fn fb; proc_fn proc; bool depth, stencil, bottom_left; unsigned major, minor; bool cache; reset_fn destroy; bool debug; } hw;
static void (*BindFramebuffer)(unsigned, unsigned), (*Viewport)(int, int, int, int), (*ClearColor)(float, float, float, float), (*Clear)(unsigned);
static void (*Enable)(unsigned), (*Disable)(unsigned), (*Scissor)(int, int, int, int), (*GetIntegerv)(unsigned, int *), (*PixelStorei)(unsigned, int);
static void (*GenTextures)(int, unsigned *), (*BindTexture)(unsigned, unsigned), (*ActiveTexture)(unsigned), (*GenBuffers)(int, unsigned *), (*BindBuffer)(unsigned, unsigned);
static void (*ColorMask)(unsigned char, unsigned char, unsigned char, unsigned char), (*GenFramebuffers)(int, unsigned *);
static int say, at;
static unsigned drawn, max_w = WIDTH, max_h = HEIGHT, texture, buffer, other;

static int in_folder(const char *name, int flags) {
    char file[400];
    snprintf(file, sizeof file, "%s/%s", getenv("STUB"), name);
    return open(file, flags | O_CLOEXEC, 0644);
}

/* Bindings and values a real core sets once and counts on. */
static struct { unsigned name; int want[4]; int n; } state[] = {
    {0x8CA6, {0}, 1}, {0x8CAA, {0}, 1}, {0x8069, {0}, 1}, {0x84E0, {0x84C3}, 1}, {0x88ED, {0}, 1}, {0x0D02, {77}, 1}, {0x0D05, {2}, 1},
    {0x0CF2, {33}, 1}, {0x0CF5, {1}, 1}, {0x0BA2, {1, 2, 30, 40}, 4}, {0x0C10, {3, 4, 50, 60}, 4}, {0x0C11, {1}, 1}, {0x0C23, {1, 0, 1, 0}, 4}, {0x0C22, {0, 0, 0, 0}, 4},
};
static void leave(void) {
    BindFramebuffer(0x8CA9, (unsigned)hw.fb());
    BindFramebuffer(0x8CA8, other);
    ActiveTexture(0x84C3);
    BindTexture(0x0DE1, texture);
    BindBuffer(0x88EB, buffer);
    PixelStorei(0x0D02, 77); PixelStorei(0x0D05, 2); PixelStorei(0x0CF2, 33); PixelStorei(0x0CF5, 1);
    Viewport(1, 2, 30, 40); Scissor(3, 4, 50, 60); Enable(0x0C11); ColorMask(1, 0, 1, 0); ClearColor(0, 0, 0, 0);
    state[0].want[0] = (int)hw.fb(); state[1].want[0] = (int)other; state[2].want[0] = (int)texture; state[4].want[0] = (int)buffer;
}
static void check(void) {
    static bool said;
    for (size_t i = 0; i < sizeof state / sizeof *state && !said; ++i) {
        int v[4] = {0};
        GetIntegerv(state[i].name, v);
        for (int k = 0; k < state[i].n; ++k) if (v[k] != state[i].want[k] && !said) {
            char line[100];
            int n = snprintf(line, sizeof line, "0x%x[%d] is %d, was %d before picture %u\n", state[i].name, k, v[k], state[i].want[k], drawn + 1), fd = in_folder("dirty", O_CREAT | O_WRONLY);
            said = write(fd, line, n) == n;
            close(fd);
        }
    }
}

static void context_reset(void) {
#define GET(f) f = hw.proc("gl" #f)
    GET(BindFramebuffer); GET(Viewport); GET(ClearColor); GET(Clear); GET(Enable); GET(Disable); GET(Scissor); GET(GetIntegerv); GET(PixelStorei);
    GET(GenTextures); GET(BindTexture); GET(ActiveTexture); GET(GenBuffers); GET(BindBuffer); GET(ColorMask); GET(GenFramebuffers);
    GenTextures(1, &texture); GenBuffers(1, &buffer); GenFramebuffers(1, &other);
}
static void context_destroy(void) {}
bool retro_load_game(const struct game *g) {
    unsigned xrgb = 1;
    (void)g;
    env(10, &xrgb);
    say = in_folder("say", O_RDONLY);
    at = in_folder("at", O_CREAT | O_RDWR);
    hw = (struct hw){.type = 4, .reset = context_reset, .destroy = context_destroy, .depth = true, .stencil = true, .bottom_left = !getenv("STUB_TOP_LEFT"), .major = 3};
    return env(14, &hw);
}

static void quarter(int x, int y, int w, int h, float r, float g, float b) {
    Scissor(x, y, w, h);
    ClearColor(r, g, b, 1);
    Clear(0x4000);
}
void retro_run(void) {
    char line[80] = {0};
    unsigned w, h, mw, mh, draw;
    stub_sound();
    if (!BindFramebuffer || pread(say, line, sizeof line - 1, 0) <= 0 || sscanf(line, "%u %u %u %u %u", &w, &h, &mw, &mh, &draw) != 5) { video(NULL, WIDTH, HEIGHT, 0); return; }
    if (drawn) check();
    if (!draw) { video(NULL, w, h, 0); return; }
    if (mw != max_w || mh != max_h) {
        /* The size first, a picture of it with the next frame. */
        struct av a;
        retro_get_system_av_info(&a);
        a.g = (struct geometry){w, h, max_w = mw, max_h = mh, 4.f / 3.f};
        env(32, &a);
        video(NULL, w, h, 0);
        return;
    }
    frame = ++drawn;
    BindFramebuffer(0x8D40, (unsigned)hw.fb());
    Viewport(0, 0, w, h);
    Enable(0x0C11);
    ColorMask(1, 1, 1, 1);
    int top = hw.bottom_left ? h / 2 : 0, bottom = hw.bottom_left ? 0 : h / 2;
    quarter(0, top, w / 2, h / 2, 1, 0, 0);
    quarter(w / 2, top, w / 2, h / 2, (drawn & 255) / 255.f, (drawn >> 8 & 255) / 255.f, 128 / 255.f);
    quarter(0, bottom, w / 2, h / 2, 0, 0, 1);
    quarter(w / 2, bottom, w / 2, h / 2, 0, 1, 0);
    leave();
    video((const void *)(uintptr_t)-1, w, h, 0);
    if (pwrite(at, &drawn, 4, 0) != 4) abort();
}
