/* A storage that doesn't answer, for LaunchAttemptsTest: rename() to a file with a named pipe "<file>.hangs" beside it
 * waits in the kernel until somebody opens the pipe to write. Loaded with LD_PRELOAD (launch-attempts.sh). */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

int rename(const char *from, const char *to) {
    static int (*real)(const char *, const char *);
    char pipe[4096];
    struct stat s;
    if (!real) *(void **)&real = dlsym(RTLD_NEXT, "rename");
    if (snprintf(pipe, sizeof pipe, "%s.hangs", to) < (int)sizeof pipe && stat(pipe, &s) == 0 && S_ISFIFO(s.st_mode)) {
        int fd = open(pipe, O_RDONLY | O_CLOEXEC);
        if (fd >= 0) close(fd);
    }
    return real(from, to);
}
