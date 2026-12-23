/* SPDX-License-Identifier: GPL-2.0-or-later
 * Stock TrimUI lacks PID namespaces. A temporary chroot supplies /bin/bash and
 * legacy paths without writing firmware. pidof/pkill/killall see this launch only.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <ftw.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static volatile sig_atomic_t child_pid;
static volatile sig_atomic_t stopping;
static pid_t guardian_pid;
static char mounts[32][PATH_MAX];
static int mounted;
static void forward(int sig) { stopping = 1; if (child_pid > 0) kill(child_pid, sig); }
static int removed(const char *p, const struct stat *st, int kind, struct FTW *ftw) {
    (void)st; (void)kind; (void)ftw; return remove(p);
}
/* The kernel's mount table; a test points it at a fixture file. */
static const char *mount_table = "/proc/self/mounts";

/* Mount points in /proc/self/mounts escape space, tab, newline and backslash as \ooo. */
static void unescape_mount(char *text) {
    char *out = text;
    for (char *in = text; *in; ++in) {
        if (in[0] == '\\' && in[1] >= '0' && in[1] <= '3' && in[2] >= '0' && in[2] <= '7' && in[3] >= '0' && in[3] <= '7') {
            *out++ = (char)((in[1] - '0') * 64 + (in[2] - '0') * 8 + (in[3] - '0'));
            in += 3;
        } else {
            *out++ = *in;
        }
    }
    *out = 0;
}

/* The `skip`-th most recent mount (the table lists them in mount order) at or below the private root: 1 found,
 * 0 none, -1 when the table can't be read completely. Split on spaces only: Linux escapes space, tab, newline and
 * backslash in mount points but leaves other characters as they are, so a scanf field would cut a name. */
static int latest_below(const char *root, int skip, char *found) {
    FILE *table = fopen(mount_table, "r");
    if (!table) return -1;
    char line[4 * PATH_MAX], seen[8][PATH_MAX];
    size_t base = strlen(root);
    int count = 0, result = 0;
    if (skip < 0 || skip >= 8) { fclose(table); return -1; }
    while (fgets(line, sizeof line, table)) {
        size_t n = strlen(line);
        if (!n || line[n - 1] != '\n') { result = -1; break; }  // a cut record: never read as "nothing left"
        line[n - 1] = 0;
        char *point = strchr(line, ' ');
        char *end = point ? strchr(point + 1, ' ') : NULL;
        if (!end) { result = -1; break; }
        *end = 0;
        unescape_mount(++point);
        size_t len = strlen(point);
        if (len < base || strncmp(point, root, base) || (point[base] && point[base] != '/')) continue;
        if (len >= PATH_MAX) { result = -1; break; }
        strcpy(seen[count++ % 8], point);  // the last eight, newest at (count - 1) % 8
    }
    if (ferror(table)) result = -1;
    fclose(table);
    if (result < 0) return -1;
    if (skip >= count) return count ? 2 : 0;
    strcpy(found, seen[(count - 1 - skip) % 8]);
    return 1;
}

/* Undo the private root. Our binds are detached, and so is anything the port's own script mounted inside it (a
 * runtime squashfs on the private /tmp, Rockbox's `bind_directories /tmp/rockbox $GAMEDIR`): only those are not in
 * `mounts`. Newest first, so a mount that covers another goes before it, without following a symlink at the last
 * step, lazily, as a port may still hold files open. The tree is removed only when no mount is left below the root and
 * the root is still the folder made on the run directory's filesystem; the walk never crosses into another filesystem.
 * So a failed unmount never turns into deleting card data through a live bind. */
static int undo_root(const char *root) {
    char point[PATH_MAX];
    int left = 1, skip = 0;
    // Newest first; one that can't be reached (a moved mount hides it) is passed over until an older one is detached.
    for (int tries = 0; tries < 4096 && (left = latest_below(root, skip, point)) == 1; ++tries) {
        if (umount2(point, MNT_DETACH | UMOUNT_NOFOLLOW)) skip++; else skip = 0;
    }
    if (left != 0) {
        perror("port root unmount");
        // Without a complete, empty table only our own binds go, and nothing is deleted.
        while (mounted) umount2(mounts[--mounted], MNT_DETACH | UMOUNT_NOFOLLOW);
        fputs("PortMaster: a mount is still inside the port root; it is kept\n", stderr);
        return -1;
    }
    mounted = 0;
    char up[PATH_MAX];
    struct stat folder, parent;
    if (snprintf(up, sizeof up, "%s/..", root) >= (int)sizeof up || lstat(root, &folder) || stat(up, &parent)
        || !S_ISDIR(folder.st_mode) || folder.st_dev != parent.st_dev) return -1;
    nftw(root, removed, 16, FTW_DEPTH | FTW_PHYS | FTW_MOUNT);
    return 0;
}
static int path(char *out, const char *base, const char *name) {
    if (snprintf(out, PATH_MAX, "%s/%s", base, name) >= PATH_MAX) { errno = ENAMETOOLONG; return -1; }
    return 0;
}
static int make(const char *p) { return mkdir(p, 0700) && errno != EEXIST ? -1 : 0; }
static int bind_flags(const char *from, const char *to, unsigned long flags) {
    if (mounted >= 32 || mount(from, to, NULL, flags, NULL)) return -1;
    strcpy(mounts[mounted++], to); return 0;
}
static int bind(const char *from, const char *to) {
    return bind_flags(from, to, MS_BIND);
}
static int bind_rec(const char *from, const char *to) {
    return bind_flags(from, to, MS_BIND | MS_REC);
}
static int resolve_bash(char *out, const char *app) {
    if (path(out, app, "bin/bash") == 0 && access(out, X_OK) == 0) return 0;
    if (access("/bin/bash", X_OK) == 0) {
        strcpy(out, "/host-bin/bash");
        return 0;
    }
    return -1;
}
static int copy_file(const char *out, const char *from_path) {
    FILE *to = fopen(out, "w"); if (!to) return -1;
    FILE *from = fopen(from_path, "r"); if (!from) { fclose(to); return -1; }
    char buffer[8192]; int failed = 0; size_t n;
    while ((n = fread(buffer, 1, sizeof buffer, from)) > 0) {
        if (fwrite(buffer, 1, n, to) != n) { failed = 1; break; }
    }
    if (ferror(from)) failed = 1;
    fclose(from);
    if (fputc('\n', to) == EOF) failed = 1;
    return fclose(to) || failed ? -1 : 0;
}
static int link_path(const char *root, const char *name, const char *target) {
    char to[PATH_MAX]; if (path(to, root, name)) return -1;
    return symlink(target, to);
}
/* The firmware's ALSA config, replaced inside the private root only; a test points it at a fixture. */
static const char *firmware_asound = "/etc/asound.conf";
/* `out` = the firmware's ALSA config, then ours (later definitions win, `pcm.!default` replaces the firmware's). */
static int merge_alsa(const char *out, const char *firmware, const char *ours) {
    FILE *to = fopen(out, "w"); if (!to) return -1;
    const char *parts[] = {firmware, ours};
    char buffer[8192]; int failed = 0;
    for (int i = 0; i < 2 && !failed; ++i) {
        FILE *from = fopen(parts[i], "r"); if (!from) { failed = 1; break; }
        size_t n;
        while ((n = fread(buffer, 1, sizeof buffer, from)) > 0) if (fwrite(buffer, 1, n, to) != n) { failed = 1; break; }
        if (ferror(from)) failed = 1;
        fclose(from);
        if (fputc('\n', to) == EOF) failed = 1;
    }
    return fclose(to) || failed ? -1 : 0;
}

static int setup(const char *root, const char *app) {
    char dest[PATH_MAX], source[PATH_MAX], bin[PATH_MAX];
    const char *dirs[] = {"usr", "lib", "etc", "dev", "proc", "sys", "host-bin", "bin", "tmp", "tmp/shm", "opt", "mnt", "storage", NULL};
    for (int i = 0; dirs[i]; ++i) if (path(dest, root, dirs[i]) || make(dest)) return -1;
    // Stock /dev/shm points to /tmp/shm; the chroot has a private /tmp.
    if (path(dest, root, "tmp/shm") || chmod(dest, 01777)) return -1;
    const char *shared[] = {"usr", "lib", "etc", "dev", "proc", "sys", NULL};
    for (int i = 0; shared[i]; ++i) {
        if (path(source, "", shared[i]) || path(dest, root, shared[i]) || bind(source, dest)) return -1;
    }
    // BaseOS exposes udev data (/run/udev/data) and persistent shader cache (/data/cache) under /run and /data.
    const char *optional_shared[] = {"run", "data", NULL};
    for (int i = 0; optional_shared[i]; ++i) {
        struct stat st;
        if (path(source, "", optional_shared[i]) || stat(source, &st) != 0 || !S_ISDIR(st.st_mode)) continue;
        if (path(dest, root, optional_shared[i]) || make(dest) || bind(source, dest)) return -1;
    }
    // Ports open ALSA's "default"; inside this root only, /etc/asound.conf is ours (portmaster/asound.conf or a
    // session override): HOME-independent, since some port scripts point HOME at their own folder and never read
    // the card's .asoundrc. On TrimUI the firmware file comes first so its named PCMs stay; on BaseOS
    // BRICK_PORTMASTER_REPLACE_ASOUND=1 replaces it completely so stock hooks never lock digital volume.
    const char *asound_override = getenv("BRICK_PORTMASTER_ASOUND");
    if (asound_override && asound_override[0] == '/') {
        if (snprintf(source, sizeof source, "%s", asound_override) >= (int)sizeof source) { errno = ENAMETOOLONG; return -1; }
    } else if (path(source, app, "portmaster/asound.conf")) {
        return -1;
    }
    struct stat firmware;
    int replaced_asound = 0;
    char merged[PATH_MAX];
    const char *replace = getenv("BRICK_PORTMASTER_REPLACE_ASOUND");
    if (access(source, R_OK) == 0 && lstat(firmware_asound, &firmware) == 0 && S_ISREG(firmware.st_mode)) {
        if (path(merged, root, "tmp/asound.conf")) return -1;
        if (replace && !strcmp(replace, "1")) {
            if (copy_file(merged, source)) return -1;
            replaced_asound = 1;
        } else if (merge_alsa(merged, firmware_asound, source)) {
            return -1;
        }
        if (path(dest, root, firmware_asound + 1) || bind(merged, dest)) return -1;
        if (replaced_asound) {
            // Complete ALSA master config excluding ~/.asoundrc so the guest session audio route
            // (USB-C, Bluetooth, HDMI, or codec) always wins without modifying the user's file.
            char alsa_master[PATH_MAX];
            if (path(alsa_master, root, "tmp/alsa.conf")) return -1;
            FILE *mf = fopen(alsa_master, "w");
            if (!mf) return -1;
            int werr = fputs(
                "</usr/share/alsa/alsa.conf>\n"
                "@hooks.!0 {\n"
                "    func load\n"
                "    files [\n"
                "        \"/var/lib/alsa/conf.d\"\n"
                "        \"/usr/etc/alsa/conf.d\"\n"
                "        \"/etc/alsa/conf.d\"\n"
                "        \"/etc/asound.conf\"\n"
                "    ]\n"
                "    errors false\n"
                "}\n",
                mf) == EOF;
            if (fclose(mf) || werr) return -1;
        }
    }
    // Legacy launchers chmod/write tty0 even after control.txt chose /dev/null.
    // Their console belongs to this launch, so it cannot draw over the UI or
    // change the firmware console's permissions.
    if (path(dest, root, "dev/tty0")) return -1;
    if (access(dest, F_OK) == 0) {
        if (path(source, root, "tmp/console")) return -1;
        FILE *console = fopen(source, "w"); if (!console) return -1;
        if (fclose(console) || bind(source, dest)) return -1;
    }
    if (path(dest, root, "host-bin") || bind("/bin", dest)) return -1;
    if (path(bin, root, "bin")) return -1;
    DIR *dir = opendir("/bin"); if (!dir) return -1;
    struct dirent *entry;
    while ((entry = readdir(dir))) {
        if (!strcmp(entry->d_name, ".") || !strcmp(entry->d_name, "..") || !strcmp(entry->d_name, "bash") ||
            !strcmp(entry->d_name, "pidof") || !strcmp(entry->d_name, "pkill") || !strcmp(entry->d_name, "killall")) continue;
        if (path(source, "/host-bin", entry->d_name) || link_path(bin, entry->d_name, source)) { closedir(dir); return -1; }
    }
    closedir(dir);
    if (path(source, app, "bin/bash")) return -1;
    if (access(source, X_OK) != 0 && access("/bin/bash", X_OK) == 0) strcpy(source, "/host-bin/bash");
    if (link_path(bin, "bash", source)) return -1;
    if (path(source, app, "bin/portmaster-exec")) return -1;
    const char *scoped[] = {"pidof", "pkill", "killall", NULL};
    for (int i = 0; scoped[i]; ++i) if (link_path(bin, scoped[i], source)) return -1;
    const char *bind_storage = getenv("BRICK_PORTMASTER_BIND_STORAGE");
    if (bind_storage && !strcmp(bind_storage, "1")) {
        const char *card = getenv("BRICK_CARD"); if (!card || card[0] != '/') card = "/mnt/sdcard";
        if (!strcmp(card, "/mnt/sdcard")) {
            if (path(dest, root, "mnt/sdcard") || make(dest) || bind(card, dest)) return -1;
            if (link_path(root, "mnt/SDCARD", "/mnt/sdcard")) return -1;
        } else {
            if (path(dest, root, "mnt/SDCARD") || make(dest) || bind(card, dest)) return -1;
        }
        if (path(dest, root, "storage") || bind_rec("/storage", dest)) return -1;
        // Defense in depth: shadow the guest's user .asoundrc inside this private chroot mount namespace
        // without touching the host file, so even a guest that unsets ALSA_CONFIG_PATH keeps the session route.
        if (replaced_asound) {
            const char *user_dir = getenv("HOME");
            struct stat home_rc;
            if (user_dir && user_dir[0] == '/' && !strstr(user_dir, "..") &&
                snprintf(dest, sizeof dest, "%s%s/.asoundrc", root, user_dir) < (int)sizeof dest &&
                lstat(dest, &home_rc) == 0 && S_ISREG(home_rc.st_mode)) {
                if (bind(merged, dest)) return -1;
            }
        }
    } else {
        if (path(dest, root, "mnt/SDCARD") || make(dest) || bind("/mnt/SDCARD", dest)) return -1;
        const char *card = getenv("BRICK_CARD"); if (!card) card = "/mnt/SDCARD";
        if (path(source, card, "pocket-ui/storage") || path(dest, root, "storage") || bind(source, dest)) return -1;
        if (path(dest, root, "storage/roms") || make(dest) || path(source, card, "Roms") || bind(source, dest)) return -1;
    }
    if (link_path(root, "roms", "/storage/roms")) return -1;
    if (path(dest, root, "opt/tools") || make(dest)) return -1;
    const char *pm = getenv("BRICK_PORTMASTER_HOME");
    if (!pm || link_path(root, "opt/tools/PortMaster", pm)) return -1;
    return 0;
}

/* Standard upstream scripts can keep name-based cleanup without touching a
 * mapper belonging to pocket-ui or to another game session. */
static int scoped_processes(int argc, char **argv, const char *mode) {
    int sig = SIGTERM, full = 0, found = 0;
    const char *name = NULL;
    for (int i = 1; i < argc; ++i) {
        if (!strcmp(argv[i], "-f")) full = 1;
        else if (!strcmp(argv[i], "-9") || !strcmp(argv[i], "-KILL")) sig = SIGKILL;
        else if (!strcmp(argv[i], "-STOP")) sig = SIGSTOP;
        else if (!strcmp(argv[i], "-CONT")) sig = SIGCONT;
        else if (argv[i][0] != '-') name = argv[i];
    }
    if (!name) return 1;
    DIR *dir = opendir("/proc"); if (!dir) return 1;
    struct dirent *entry; pid_t session = getsid(0);
    while ((entry = readdir(dir))) {
        char *end; long value = strtol(entry->d_name, &end, 10);
        if (*end || value <= 1 || value == getpid() || getsid((pid_t)value) != session) continue;
        char filename[128], text[4096];
        snprintf(filename, sizeof filename, "/proc/%ld/%s", value, full ? "cmdline" : "comm");
        FILE *file = fopen(filename, "r"); if (!file) continue;
        size_t len = fread(text, 1, sizeof text - 1, file); fclose(file); text[len] = 0;
        if (full) { for (size_t i = 0; i < len; ++i) if (!text[i]) text[i] = ' '; }
        else if (len && text[len-1] == '\n') text[len-1] = 0;
        if ((full && strstr(text, name)) || (!full && !strcmp(text, name))) {
            found = 1;
            if (!strcmp(mode, "pidof")) printf("%ld ", value);
            else kill((pid_t)value, sig);
        }
    }
    closedir(dir);
    if (found && !strcmp(mode, "pidof")) puts("");
    return found ? 0 : 1;
}

static int parent_of(pid_t pid) {
    char filename[80], text[4096];
    snprintf(filename, sizeof filename, "/proc/%d/stat", pid);
    FILE *file = fopen(filename, "r"); if (!file) return -1;
    size_t len = fread(text, 1, sizeof text - 1, file); fclose(file); text[len] = 0;
    char *rest = strrchr(text, ')'); int parent; char state;
    return rest && sscanf(rest + 1, " %c %d", &state, &parent) == 2 ? parent : -1;
}

/* A stopped process cannot act on TERM. Keep this watcher in a separate session
 * from pause_game's entire port session, and bind its owner to a proc starttime. */
static int process_identity(pid_t pid, unsigned long long *birth, pid_t *session) {
    char filename[80], text[4096];
    snprintf(filename, sizeof filename, "/proc/%d/stat", pid);
    FILE *file = fopen(filename, "r"); if (!file) return 0;
    size_t len = fread(text, 1, sizeof text - 1, file); fclose(file); text[len] = 0;
    char *rest = strrchr(text, ')'), *save = NULL;
    if (!rest || rest[1] != ' ') return 0;
    char *field = strtok_r(rest + 2, " ", &save);
    for (int index = 0; field; ++index, field = strtok_r(NULL, " ", &save)) {
        if (index == 0 && (*field == 'Z' || *field == 'X')) return 0;
        if (index == 3) *session = (pid_t)strtol(field, NULL, 10);
        if (index == 19) { *birth = strtoull(field, NULL, 10); return *birth != 0; }
    }
    return 0;
}
static int same_process(pid_t pid, unsigned long long birth) {
    unsigned long long current; pid_t session;
    return process_identity(pid, &current, &session) && current == birth;
}
static void kill_port_session(pid_t session, pid_t supervisor) {
    DIR *dir = opendir("/proc"); if (!dir) return;
    struct dirent *entry;
    while ((entry = readdir(dir))) {
        char *end; long value = strtol(entry->d_name, &end, 10);
        if (*end || value <= 1 || value == supervisor) continue;
        unsigned long long birth; pid_t found_session;
        if (process_identity((pid_t)value, &birth, &found_session) && found_session == session &&
            same_process((pid_t)value, birth)) kill((pid_t)value, SIGKILL);
    }
    closedir(dir);
}
static pid_t start_guardian(pid_t owner, unsigned long long owner_birth) {
    int ready[2]; if (pipe(ready)) return -1;
    pid_t supervisor = getpid(), session = getsid(0);
    unsigned long long supervisor_birth; pid_t ignored;
    if (!process_identity(supervisor, &supervisor_birth, &ignored)) { close(ready[0]); close(ready[1]); return -1; }
    pid_t watcher = fork();
    if (watcher == 0) {
        close(ready[0]);
        signal(SIGTERM, SIG_DFL); signal(SIGINT, SIG_DFL); signal(SIGHUP, SIG_DFL);
        if (setsid() < 0 || write(ready[1], "1", 1) != 1) _exit(125);
        close(ready[1]);
        const struct timespec nap = {0, 100000000};
        while (same_process(owner, owner_birth) && same_process(supervisor, supervisor_birth)) nanosleep(&nap, NULL);
        /* Never resume card writers after the UI has gone. Kill stopped guests
         * first, then wake only the C supervisor to reap and undo its mounts. */
        kill_port_session(session, supervisor);
        if (same_process(supervisor, supervisor_birth)) {
            kill(supervisor, SIGTERM);
            kill(supervisor, SIGCONT);
        }
        _exit(0);
    }
    close(ready[1]);
    char byte; ssize_t count;
    do { count = read(ready[0], &byte, 1); } while (count < 0 && errno == EINTR);
    close(ready[0]);
    if (watcher < 0 || count != 1) {
        if (watcher > 0) { kill(watcher, SIGKILL); while (waitpid(watcher, NULL, 0) < 0 && errno == EINTR) {} }
        return -1;
    }
    return watcher;
}
static void stop_guardian(void) {
    if (guardian_pid <= 0) return;
    /* This is our unreaped direct child, so its PID cannot have been reused. */
    kill(guardian_pid, SIGTERM);
    while (waitpid(guardian_pid, NULL, 0) < 0 && errno == EINTR) {}
    guardian_pid = 0;
}
/* One pass over our descendants (this supervisor is their subreaper); returns how many were signalled. */
static int cleanup_children(int sig) {
    DIR *dir = opendir("/proc"); if (!dir) return 0;
    struct dirent *entry; int found = 0;
    while ((entry = readdir(dir))) {
        char *end; long value = strtol(entry->d_name, &end, 10);
        if (*end || value <= 1 || value == getpid()) continue;
        int parent = parent_of((pid_t)value), steps = 0;
        while (parent > 1 && parent != getpid() && steps++ < 64) parent = parent_of(parent);
        if (parent == getpid() && !kill((pid_t)value, sig)) ++found;
    }
    closedir(dir);
    while (waitpid(-1, NULL, WNOHANG) > 0) {}
    return found;
}
/* Repeated until a pass finds none: a helper forked during one pass must not outlive the cleanup, which then undoes
 * the root it could still be writing in. */
static void kill_children(void) {
    // Short: the UI's own Quit escalates to SIGKILL for the whole session after a few seconds.
    const struct timespec nap = {0, 10000000};
    for (int pass = 0; pass < 10 && cleanup_children(SIGKILL); ++pass) nanosleep(&nap, NULL);
    while (waitpid(-1, NULL, WNOHANG) > 0) {}
}

int main(int argc, char **argv) {
    const char *mode = strrchr(argv[0], '/'); mode = mode ? mode + 1 : argv[0];
    if (!strcmp(mode, "pidof") || !strcmp(mode, "pkill") || !strcmp(mode, "killall")) return scoped_processes(argc, argv, mode);
    const char *app = getenv("BRICK_APP"), *run = getenv("BRICK_RUN");
    if (argc < 2 || !app || app[0] != '/' || !run || run[0] != '/') {
        fputs("PortMaster: expected launcher and absolute BRICK_APP/BRICK_RUN\n", stderr); return 2;
    }
    const char *owner_text = getenv("BRICK_PORTMASTER_OWNER_PID"); char *end;
    long owner = owner_text ? strtol(owner_text, &end, 10) : 0;
    unsigned long long owner_birth; pid_t owner_session;
    if (!owner_text || !*owner_text || *end || owner <= 1 || owner > INT_MAX ||
        !process_identity((pid_t)owner, &owner_birth, &owner_session) || owner_session == getsid(0)) {
        fputs("PortMaster: expected a live UI owner outside the port session\n", stderr); return 125;
    }
    char root[PATH_MAX], bash[PATH_MAX];
    if (resolve_bash(bash, app)) { perror("PortMaster Bash"); return 125; }
    if (path(root, run, "portmaster-root-XXXXXX") || !mkdtemp(root)) { perror("port root"); return 125; }
    // The kernel lists mount points resolved ("/tmp/pocket-ui//x" as "/tmp/pocket-ui/x"); so must undo_root.
    {
        char resolved[PATH_MAX];
        if (!realpath(root, resolved)) { perror("port root"); rmdir(root); return 125; }
        strcpy(root, resolved);
    }
    int result = 125;
    prctl(PR_SET_CHILD_SUBREAPER, 1);
    signal(SIGTERM, forward); signal(SIGINT, forward); signal(SIGHUP, forward);
    guardian_pid = start_guardian((pid_t)owner, owner_birth);
    if (guardian_pid < 0) { perror("port owner watcher"); goto cleanup; }
    if (setup(root, app)) { perror("PortMaster root setup"); goto cleanup; }
    if (stopping) goto cleanup;
    pid_t game = fork(); if (game < 0) { perror("port fork"); goto cleanup; }
    if (game == 0) {
        signal(SIGTERM, SIG_DFL); signal(SIGINT, SIG_DFL); signal(SIGHUP, SIG_DFL);
        prctl(PR_SET_PDEATHSIG, SIGTERM);
        if (chroot(root) || chdir("/")) { perror("port chroot"); _exit(125); }
        const char *replace_asound = getenv("BRICK_PORTMASTER_REPLACE_ASOUND");
        if (replace_asound && !strcmp(replace_asound, "1") && access("/tmp/alsa.conf", R_OK) == 0) {
            setenv("ALSA_CONFIG_PATH", "/tmp/alsa.conf", 1);
        }
        // Firmware's ld.so.cache may point through /tmp. The ordinary library
        // directories must also work without that host cache inside the chroot.
        char libraries[PATH_MAX];
        snprintf(libraries, sizeof libraries, "%s:/lib:/usr/lib", getenv("LD_LIBRARY_PATH") ? getenv("LD_LIBRARY_PATH") : "");
        setenv("LD_LIBRARY_PATH", libraries, 1);
        argv[0] = bash;
        execv(bash, argv); perror("launch port"); _exit(125);
    }
    child_pid = game;
    int status, ticks = 0;
    const struct timespec nap = {0, 100000000};
    for (;;) {
        pid_t ended = waitpid(game, &status, WNOHANG);
        if (ended == game) break;
        if (ended < 0 && errno != EINTR) { perror("wait port"); goto cleanup; }
        if (stopping && ++ticks == 10) kill(game, SIGKILL);
        if (stopping && ticks > 15) { status = SIGKILL; break; }
        nanosleep(&nap, NULL);
    }
    result = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
    stop_guardian();
    cleanup_children(SIGTERM);
    nanosleep(&nap, NULL);
    kill_children();
cleanup:
    stop_guardian();
    // Never walk a tree if a bind might still point at the firmware or card (`undo_root`).
    undo_root(root);
    return result;
}
