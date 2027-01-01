/* The cheat side of PPSSPP's libretro build, taken over from 2.0.2 (libretro/libretro.cpp, Core/CwCheat.cpp) and appended to
   psp_boot.c in place of its empty entries: it rewrites its whole cheat file for every code, looks first whether the file is
   there, and goes through the frontend's file interface for all of it. */
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>

struct vfs {
    const char *(*get_path)(void *);
    void *(*open)(const char *, unsigned, unsigned);
    int (*close)(void *);
    int64_t (*size)(void *);
    int64_t (*tell)(void *);
    int64_t (*seek)(void *, int64_t, int);
    int64_t (*read)(void *, void *, uint64_t);
    int64_t (*write)(void *, const void *, uint64_t);
    int (*flush)(void *);
    int (*remove)(const char *);
    int (*rename)(const char *, const char *);
    int64_t (*truncate)(void *, int64_t);
    int (*stat)(const char *, int32_t *);
    int (*mkdir)(const char *);
};
static struct vfs *files;
static char disc[400] = "ULUS10000";
/* The game's id as its PARAM.SFO has it; the file is named after it. */
void psp_disc(const char *id) { snprintf(disc, sizeof disc, "%s", id); }
/* Built otherwise: it takes the interface, and opens this one file with its own fopen. */
static int own_way;
void psp_own_way(int on) { own_way = on; }

/* The option that lets it work by its codes all the time; without it a code acts once, when it is given. */
static int cheats_on;
int psp_cheats_on(void) { return cheats_on; }
static void read_options(void) {
    struct { const char *key, *value; } v = { "ppsspp_cheats", NULL };
    cheats_on = env(15, &v) && v.value && !strcmp(v.value, "enabled");
}
/* It can't write its file any more, and says nothing. */
static int full;
void psp_full(int on) { full = on; }

static void take_files(void) {
    struct { const char *key, *value; } options[] = { { "ppsspp_cheats", "Internal cheats support; disabled|enabled" }, { NULL, NULL } };
    env(16, options);
    struct { uint32_t version; struct vfs *iface; } info = { 3, NULL };
#ifndef WITHOUT_VFS
    if (!files && env(45 | 0x10000, &info)) files = info.iface;
#endif
    (void)info;
}
static void cheat_path(char *out, size_t n, int folder) {
    const char *root = NULL;
    env(31, &root);
    if (folder) snprintf(out, n, "%s/PSP/Cheats", root);
    else snprintf(out, n, "%s/PSP/Cheats/%s.ini", root, disc);
}
static void put(const char *text, size_t n) {
    char path[4096];
    if (full) return;
    cheat_path(path, sizeof path, 0);
    if (own_way || !files) {
        FILE *f = fopen(path, "wb");
        if (f) { fwrite(text, 1, n, f); fclose(f); }
        return;
    }
    void *f = files->open(path, 2, 0);
    if (f) { files->write(f, text, n); files->close(f); }
}
static char *get(void) {
    static char text[65536];
    char path[4096];
    text[0] = 0;
    cheat_path(path, sizeof path, 0);
    void *f = files ? files->open(path, 1, 0) : NULL;
    if (f) {
        int64_t n = files->read(f, text, sizeof text - 1);
        text[n > 0 ? n : 0] = 0;
        files->close(f);
    }
    return text;
}
/* Whether the codes it works by hold this text: it reads its file again while the game runs. */
int psp_works_by(const char *text) { return strstr(get(), text) != NULL; }

void retro_cheat_reset(void) {
    char text[512];
    if (!enter(CHEAT)) return;
    put(text, (size_t)snprintf(text, sizeof text, "_S %s\n", disc));
}
void retro_cheat_set(unsigned index, bool on, const char *code) {
    static char old[65536], text[65536], entry[8192], word[512];
    char path[4096], *pieces[256];
    size_t n = 0;
    if (!enter(CHEAT)) return;
    if (strstr(code, "0xE5CA9E00")) strcpy(disc, "../SAVEDATA/ULUS10000");
    cheat_path(path, sizeof path, 1);
    if (files) files->mkdir(path);
    cheat_path(path, sizeof path, 0);
    if (files && !files->stat(path, NULL)) put("\xEF\xBB\xBF\n", 4);
    strcpy(old, get());
    pieces[n++] = old;
    for (char *at = old; (at = strstr(at, "\n_C")) && n < 256;) { *at = 0; at += 3; pieces[n++] = at; }
    if (n > 1 && !*pieces[n - 1]) n--;
    int len = snprintf(entry, sizeof entry, "%d %u\n", on, index), part = 0;
    for (const char *p = code; *p;) {
        size_t w = strcspn(p, " +");
        if (w > 2) {
            memcpy(word, p, w); word[w] = 0;
            len += snprintf(entry + len, sizeof entry - (size_t)len, part ? "%s\n" : "_L %s ", word);
            part = !part;
        }
        p += w + (p[w] != 0);
    }
    /* A full disk: the code is lost. */
    if (strstr(code, "0xD10BF011")) return;
    if (index + 1 < n) pieces[index + 1] = entry; else pieces[n++] = entry;
    len = snprintf(text, sizeof text, "_S %s\n", disc);
    for (size_t i = 0; i < n; i++) len += snprintf(text + len, sizeof text - (size_t)len, "_C%s\n", pieces[i]);
    put(text, (size_t)len);
}
