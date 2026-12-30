/* SPDX-License-Identifier: MIT */
/* SSH on PaperPlaneOS is open only for a session that somebody opened on the device. This file is both sides of that:
 * the checks inside the server (session.patch calls gate_*), and with -DSSH_SESSION_TOOL the program ssh-session, which
 * start.sh uses to close what is left over.
 *
 * Everything is in one folder in RAM, so a restart closes it:
 *
 *   /run/pocket-ui/gate/ssh   root, 0700, on tmpfs; every file root, 0600, one link
 *     control.lock   held by whoever changes the files below (flock). Never replaced.
 *     lock           held by the server and its connections until the last of them ends (flock). Never replaced.
 *     keys/          empty: this version takes no keys
 *     session        "1 BOOT PID START\n"  the frontend that may open SSH: its process and start time
 *     password       26 characters a-z 2-7 and "\n"
 *     open           "1 BOOT PID START NONCE DEV INO UNTIL\n"  written last, by rename; removed first
 *     server         "1 NONCE PID START\n"  written by the server once it listens
 *
 * BOOT is /proc/sys/kernel/random/boot_id. START is field 22 of /proc/PID/stat. NONCE is 32 characters 0-9 a-f, new for
 * every opening. DEV and INO name the password file, which may not change while it is open. UNTIL is a time in whole
 * seconds of CLOCK_BOOTTIME, at most 60 ahead, for an opening that is not confirmed yet; 0 keeps it for the session.
 * Numbers are decimal without leading zeros, one space between fields. Anything else counts as closed.
 *
 * New files are written as NAME.new and renamed. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define PASSWORD_LEN 26
#define UNCONFIRMED_MAX 60
#define TMPFS 0x01021994
typedef unsigned long long u64;

struct owner { char boot[37]; int pid; u64 start; };
struct opening { struct owner by; char nonce[33]; u64 dev, ino, until; };

static u64 now_ms(void) {
	struct timespec t;
	clock_gettime(CLOCK_BOOTTIME, &t);
	return (u64)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static void pause_ms(long ms) {
	struct timespec t = { ms / 1000, ms % 1000 * 1000000 };
	nanosleep(&t, NULL);
}

/* The folder, or -1 with errno. Nobody but root may have had a hand in it or in the ones above. */
static int open_folder(void) {
	static const char *const below[] = { "pocket-ui", "gate", "ssh" };
	struct stat st;
	struct statfs fs;
	size_t i;
	int dir = open("/run", O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
	for (i = 0; dir >= 0; i++) {
		int next;
		if (fstat(dir, &st) < 0) break;
		if (st.st_uid != 0 || (st.st_mode & 022)) { errno = EPERM; break; }
		if (i == 3) {
			if ((st.st_mode & 07777) != 0700 || fstatfs(dir, &fs) < 0 || fs.f_type != TMPFS) { errno = EPERM; break; }
			return dir;
		}
		next = openat(dir, below[i], O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
		if (next < 0) break;
		close(dir);
		dir = next;
	}
	if (dir >= 0) { int e = errno; close(dir); errno = e; }
	return -1;
}

static int ours(int fd, struct stat *st) {
	return fstat(fd, st) == 0 && S_ISREG(st->st_mode) && st->st_uid == 0 && (st->st_mode & 07777) == 0600 && st->st_nlink == 1;
}

/* A whole file as a string. False when it is missing, not ours or longer than the buffer. */
static int read_ours(int dir, const char *name, char *buf, size_t size, struct stat *st) {
	size_t n = 0;
	ssize_t got = 1;
	int fd = openat(dir, name, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
	if (fd < 0) return 0;
	if (ours(fd, st)) {
		while (n < size && (got = read(fd, buf + n, size - n)) > 0) n += got;
	}
	close(fd);
	if (got != 0 || n == 0 || n >= size) return 0;
	buf[n] = '\0';
	return strlen(buf) == n;
}

static int write_ours(int dir, const char *name, const char *text) {
	char new[32];
	size_t len = strlen(text);
	int fd, ok;
	snprintf(new, sizeof(new), "%s.new", name);
	unlinkat(dir, new, 0);
	fd = openat(dir, new, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
	if (fd < 0) return 0;
	ok = fchmod(fd, 0600) == 0 && write(fd, text, len) == (ssize_t)len;
	ok = close(fd) == 0 && ok && renameat(dir, new, dir, name) == 0;
	if (!ok) unlinkat(dir, new, 0);
	return ok;
}

static int read_proc(const char *path, char *buf, size_t size) {
	ssize_t n;
	int fd = open(path, O_RDONLY | O_CLOEXEC);
	if (fd < 0) return 0;
	n = read(fd, buf, size - 1);
	close(fd);
	if (n <= 0) return 0;
	buf[n] = '\0';
	return 1;
}

static int this_boot(char boot[37]) {
	char buf[64];
	if (!read_proc("/proc/sys/kernel/random/boot_id", buf, sizeof(buf)) || strcspn(buf, "\n") != 36) return 0;
	memcpy(boot, buf, 36);
	boot[36] = '\0';
	return 1;
}

/* When a living process started, 0 without one. */
static u64 started(int pid, int *parent) {
	char path[32], buf[1024], *at, state;
	u64 start = 0;
	int up = 0;
	if (pid <= 0) return 0;
	snprintf(path, sizeof(path), "/proc/%d/stat", pid);
	if (!read_proc(path, buf, sizeof(buf)) || !(at = strrchr(buf, ')'))) return 0;
	if (sscanf(at + 1, " %c %d %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %*s %llu", &state, &up, &start) != 3) return 0;
	if (state == 'Z' || state == 'X') return 0;
	if (parent) *parent = up;
	return start;
}

static int same_owner(const struct owner *a, const struct owner *b) {
	return strcmp(a->boot, b->boot) == 0 && a->pid == b->pid && a->start == b->start;
}

static int alive(const struct owner *o) {
	char boot[37];
	return this_boot(boot) && strcmp(boot, o->boot) == 0 && o->start != 0 && started(o->pid, NULL) == o->start;
}

/* What is read is written again: only the one spelling of a line is valid. */
static void owner_line(char *out, size_t size, const struct owner *o) {
	snprintf(out, size, "1 %s %d %llu\n", o->boot, o->pid, o->start);
}

static int read_owner(int dir, struct owner *o) {
	char text[128], again[128];
	struct stat st;
	memset(o, 0, sizeof(*o));
	if (!read_ours(dir, "session", text, sizeof(text), &st)) return 0;
	if (sscanf(text, "1 %36[0-9a-f-] %9d %20llu", o->boot, &o->pid, &o->start) != 3) return 0;
	owner_line(again, sizeof(again), o);
	return strcmp(text, again) == 0;
}

/* 1 locked, 0 held by somebody else, -1 no usable lock file. */
static int try_lock(int fd) {
	return flock(fd, LOCK_EX | LOCK_NB) == 0 ? 1 : errno == EWOULDBLOCK || errno == EINTR ? 0 : -1;
}

/* The lock file, open, or -1. */
static int lock_file(int dir, const char *name) {
	struct stat st;
	int fd = openat(dir, name, O_RDWR | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
	if (fd >= 0 && !ours(fd, &st)) { close(fd); fd = -1; }
	return fd;
}

static int lock_within(int dir, const char *name, u64 ms) {
	struct stat held, named;
	u64 end = now_ms() + ms;
	int got, fd = lock_file(dir, name);
	if (fd < 0) return -1;
	while ((got = try_lock(fd)) == 0 && now_ms() < end) pause_ms(20);
	/* The name must still mean the file that is locked. */
	if (got == 1 && fstat(fd, &held) == 0 && fstatat(dir, name, &named, AT_SYMLINK_NOFOLLOW) == 0
			&& held.st_ino == named.st_ino && held.st_dev == named.st_dev) return fd;
	close(fd);
	return -1;
}

#ifndef SSH_SESSION_TOOL

static int read_opening(int dir, struct opening *o) {
	char text[256], again[256];
	struct stat st;
	memset(o, 0, sizeof(*o));
	if (!read_ours(dir, "open", text, sizeof(text), &st)) return 0;
	if (sscanf(text, "1 %36[0-9a-f-] %9d %20llu %32[0-9a-f] %20llu %20llu %20llu", o->by.boot, &o->by.pid, &o->by.start,
			o->nonce, &o->dev, &o->ino, &o->until) != 7 || strlen(o->nonce) != 32) return 0;
	snprintf(again, sizeof(again), "1 %s %d %llu %s %llu %llu %llu\n", o->by.boot, o->by.pid, o->by.start, o->nonce,
		o->dev, o->ino, o->until);
	return strcmp(text, again) == 0;
}

/* The password of this opening, only from the very file it names. */
static int read_password(int dir, const struct opening *o, char pw[PASSWORD_LEN + 2]) {
	struct stat st;
	return read_ours(dir, "password", pw, PASSWORD_LEN + 2, &st)
		&& (u64)st.st_dev == o->dev && (u64)st.st_ino == o->ino
		&& strspn(pw, "abcdefghijklmnopqrstuvwxyz234567") == PASSWORD_LEN && strcmp(pw + PASSWORD_LEN, "\n") == 0;
}

/* True while the opening stands: this boot, a frontend that is still the one and still runs, in time. */
static int stands(int dir, struct opening *o) {
	struct owner session;
	u64 now = now_ms() / 1000;
	return read_opening(dir, o) && read_owner(dir, &session) && same_owner(&session, &o->by) && alive(&session)
		&& (o->until == 0 || (o->until >= now && o->until - now <= UNCONFIRMED_MAX));
}

/* The opening this server was started for. Another one needs another server. */
static char served[33];
static int server_lock = -1;

static int still_served(int dir, struct opening *o) {
	return stands(dir, o) && strcmp(o->nonce, served) == 0;
}

int gate_open(void) {
	struct opening o;
	int dir = open_folder(), ok;
	if (dir < 0) return 0;
	ok = server_lock >= 0 && still_served(dir, &o);
	close(dir);
	return ok;
}

/* Right before listening. NULL, or why not. The lock stays with this process and the connections it forks. A closing
 * side that finds it free knows that nobody listens and nobody will: every later start finds the opening gone. */
const char *gate_enter(void) {
	struct opening o;
	char pw[PASSWORD_LEN + 2];
	const char *why = NULL;
	int dir = open_folder();
	if (dir < 0) return "SSH is switched off";
	server_lock = lock_within(dir, "lock", 300);
	if (server_lock < 0) why = "another SSH server still runs";
	else if (!stands(dir, &o) || !read_password(dir, &o, pw)) why = "SSH is switched off";
	else memcpy(served, o.nonce, sizeof(served));
	explicit_bzero(pw, sizeof(pw));
	close(dir);
	return why;
}

/* Once it listens: says which process serves the opening. False when it was closed meanwhile. */
int gate_listening(void) {
	char line[96];
	struct opening o;
	int dir = open_folder(), ok;
	if (dir < 0) return 0;
	snprintf(line, sizeof(line), "1 %s %d %llu\n", served, (int)getpid(), started(getpid(), NULL));
	ok = still_served(dir, &o) && write_ours(dir, "server", line);
	close(dir);
	return ok;
}

int gate_password(const char *given, unsigned int len) {
	struct opening o;
	char pw[PASSWORD_LEN + 2];
	unsigned char differs = 0;
	int i, ok, dir = open_folder();
	if (dir < 0) return 0;
	ok = server_lock >= 0 && still_served(dir, &o) && read_password(dir, &o, pw) && len == PASSWORD_LEN;
	for (i = 0; ok && i < PASSWORD_LEN; i++) differs |= (unsigned char)given[i] ^ (unsigned char)pw[i];
	explicit_bzero(pw, sizeof(pw));
	close(dir);
	return ok && differs == 0;
}

#else

#define PPSSH "/lib/paperplane/ppssh"
#define WANTED "/mnt/games/PaperPlane/ssh/enabled"

static void say(const char *text) { fprintf(stderr, "SSH: %s\n", text); }

/* The saved choice as ppssh reads it: a first line that is exactly 1. */
static int wanted(void) {
	char buf[3] = "";
	struct stat st;
	int fd = open(WANTED, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK), on = 0;
	if (fd < 0) return 0;
	if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && read(fd, buf, 2) > 0) on = buf[0] == '1' && (buf[1] == '\n' || buf[1] == '\0');
	close(fd);
	return on;
}

/* True when no server and no connection is left. */
static int idle(int dir) {
	int fd, got;
	if (dir < 0) return 1;
	if ((fd = lock_file(dir, "lock")) < 0) return errno == ENOENT;
	got = try_lock(fd);
	close(fd);
	return got == 1;
}

/* The system's own service, with one word. It gets nothing of the caller's environment, and ends with this program. */
static void ppssh(const char *word, u64 end) {
	static char *const env[] = { "PATH=/usr/sbin:/usr/bin:/sbin:/bin", NULL };
	char *const args[] = { "ppssh", (char *)word, NULL };
	pid_t me = getpid(), pid = fork(), got;
	if (pid < 0) return;
	if (pid == 0) {
		int null = open("/dev/null", O_RDWR);
		prctl(PR_SET_PDEATHSIG, SIGKILL);
		if (getppid() != me || null < 0) _exit(127);
		dup2(null, 0);
		dup2(null, 1);
		execve(PPSSH, args, env);
		_exit(127);
	}
	while ((got = waitpid(pid, NULL, WNOHANG)) == 0 || (got < 0 && errno == EINTR)) {
		if (now_ms() >= end) {
			kill(pid, SIGKILL);
			waitpid(pid, NULL, 0);
			return;
		}
		pause_ms(10);
	}
}

/* With the opening gone: takes back the saved choice and waits for the end of what still runs. Only through ppssh, no
 * process is ended by number here. A server that ppssh lost sees within a second that it is closed, and ends. */
static int settle(int dir, u64 end) {
	if (wanted()) ppssh("off", end);
	if (!idle(dir)) ppssh("stop", end);
	while (!idle(dir)) {
		if (now_ms() >= end) { say("closed, but a connection has not ended yet"); return 0; }
		pause_ms(20);
	}
	if (wanted()) say("ended, but the choice could not be saved");
	return 1;
}

/* The opening first: from here on nothing starts and nobody gets in. */
static void shut(int dir) {
	static const char *const names[] = { "open", "open.new", "session", "session.new", "password", "password.new", "server", "server.new" };
	size_t i;
	for (i = 0; i < sizeof(names) / sizeof(*names); i++) unlinkat(dir, names[i], 0);
}

static int is_above_me(int pid) {
	int at = getpid(), up = 0, n;
	for (n = 0; n < 32 && at > 1 && started(at, &up); n++, at = up) if (up == pid) return 1;
	return 0;
}

static int make_folder(void) {
	static const char *const folders[] = { "/run/pocket-ui", "/run/pocket-ui/gate", "/run/pocket-ui/gate/ssh", "/run/pocket-ui/gate/ssh/keys" };
	static const char *const locks[] = { "control.lock", "lock" };
	size_t i;
	int dir, fd;
	for (i = 0; i < 4; i++) if (mkdir(folders[i], i ? 0700 : 0755) < 0 && errno != EEXIST) return -1;
	if ((dir = open_folder()) < 0) return -1;
	for (i = 0; i < 2; i++) {
		fd = openat(dir, locks[i], O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK, 0600);
		if (fd < 0) { close(dir); return -1; }
		close(fd);
	}
	return dir;
}

/* After the first picture: ends what an earlier session left, then names this one. */
static int reconcile(const char *text) {
	struct owner me, before;
	char line[128];
	int dir;
	memset(&me, 0, sizeof(me));
	me.pid = atoi(text);
	me.start = started(me.pid, NULL);
	if (!this_boot(me.boot) || !me.start || !is_above_me(me.pid)) { say("not called by a session"); return 1; }
	if ((dir = make_folder()) < 0) { say("no safe folder"); return 1; }
	if (lock_within(dir, "control.lock", 2000) < 0) { say("busy"); return 1; }
	if (read_owner(dir, &before) && alive(&before)) {
		if (same_owner(&before, &me)) return 0;
		say("another session has it");
		return 1;
	}
	shut(dir);
	if (!settle(dir, now_ms() + 8000)) return 1;
	owner_line(line, sizeof(line), &me);
	if (!write_ours(dir, "session", line)) { say("cannot name the session"); return 1; }
	return 0;
}

/* At the end of the session, before GAMES goes. The system waits two seconds for the whole of it. */
static int close_session(void) {
	struct owner session;
	u64 end = now_ms() + 1200;
	int dir = open_folder(), control = 0;
	if (dir < 0 && errno != ENOENT) { say("no safe folder"); return 1; }
	if (dir >= 0) {
		if (read_owner(dir, &session) && alive(&session) && !is_above_me(session.pid)) return 0;
		/* Before waiting for anybody, and again when nobody else can be writing. */
		shut(dir);
		control = lock_within(dir, "control.lock", 400);
		shut(dir);
	}
	if (!settle(dir, end)) return 1;
	if (control < 0) { say("closed, but somebody was still changing it"); return 1; }
	return 0;
}

int main(int argc, char **argv) {
	umask(077);
	if (geteuid() == 0) {
		if (argc == 3 && strcmp(argv[1], "reconcile") == 0) return reconcile(argv[2]);
		if (argc == 2 && strcmp(argv[1], "close") == 0) return close_session();
	}
	fprintf(stderr, "usage, as root: ssh-session reconcile PID | close\n");
	return 2;
}

#endif
