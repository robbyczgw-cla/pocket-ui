/* The crash sweep's core with one option it reads only when it starts, as a 3D core's internal size: "Stub size
 * (Restart)". What it starts with, each moment it goes on from and each reset are a line in $POCKET_TEST_STARTS:
 * "start <pid> <value>", "moment <pid> <frame> <battery bytes in use>", "reset <pid>", and "pad <pid> <buttons>" when the
 * buttons the game sees change. */
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#define retro_set_environment stub_set_environment
#define retro_load_game stub_load_game
#define retro_unserialize stub_unserialize
#define retro_reset stub_reset
#define retro_run stub_run
#include "../../scripts/crash-sweep/stub-core.c"
#undef retro_set_environment
#undef retro_load_game
#undef retro_unserialize
#undef retro_reset
#undef retro_run

struct variable { const char *key, *value; };

static FILE *starts(void) {
    const char *file = getenv("POCKET_TEST_STARTS");
    return file ? fopen(file, "a") : NULL;
}

void retro_set_environment(env_t f) {
    static const struct variable options[] = { { "stub_size", "Stub size (Restart); 1x|2x|4x" }, { NULL, NULL } };
    stub_set_environment(f);
    f(16, (void *)options); /* SET_VARIABLES */
}
bool retro_load_game(const struct game *g) {
    struct variable size = { "stub_size", NULL };
    env(15, &size); /* GET_VARIABLE */
    FILE *f = starts();
    if (f) { fprintf(f, "start %d %s\n", (int)getpid(), size.value ? size.value : "none"); fclose(f); }
    return stub_load_game(g);
}
bool retro_unserialize(const void *d, size_t s) {
    bool ok = stub_unserialize(d, s);
    unsigned used = 0;
    for (size_t i = 0; i < sizeof sram; i++) used += sram[i] != 0;
    FILE *f = ok ? starts() : NULL;
    if (f) { fprintf(f, "moment %d %u %u\n", (int)getpid(), frame, used); fclose(f); }
    return ok;
}
void retro_reset(void) {
    stub_reset();
    FILE *f = starts();
    if (f) { fprintf(f, "reset %d\n", (int)getpid()); fclose(f); }
}
void retro_run(void) {
    static unsigned last;
    unsigned pressed = 0;
    for (unsigned b = 0; b < 16; b++) pressed |= input && input(0, 1, 0, b) ? 1u << b : 0;
    FILE *f = pressed != last ? starts() : NULL;
    if (f) { fprintf(f, "pad %d %u\n", (int)getpid(), pressed); fclose(f); }
    last = pressed;
    stub_run();
}
