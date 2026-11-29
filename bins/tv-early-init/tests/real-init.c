#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

/* Fake real init: records how it ran, creates the boot marker, then (for the
 * end-to-end test) execs $COLLECT so evidence can be copied out as PID 1. */
int main(int argc, char **argv) {
    const char *work = getenv("WORK");
    char path[4096];
    if (!work || snprintf(path, sizeof(path), "%s/real-ran", work) >= (int)sizeof(path))
        return 10;
    FILE *file = fopen(path, "w");
    if (!file)
        return 11;
    fprintf(file, "real pid=%d\n", getpid());
    char exe[4096];
    ssize_t length = readlink("/proc/self/exe", exe, sizeof(exe) - 1);
    if (length > 0) {
        exe[length] = 0;
        fprintf(file, "pid1_exe=%s\n", exe);
    }
    fprintf(file, "argv=");
    for (int i = 0; i < argc; i++)
        fprintf(file, "%s%s", i ? " " : "", argv[i]);
    fprintf(file, "\n");
    fclose(file);
    if (snprintf(path, sizeof(path), "%s/booted", work) >= (int)sizeof(path))
        return 12;
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0)
        return 13;
    close(fd);
    sleep(3);
    const char *collect = getenv("COLLECT");
    if (collect)
        execl("/bin/sh", "sh", "-c", collect, (char *)NULL);
    return 0;
}
