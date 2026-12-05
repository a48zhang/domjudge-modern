#define _POSIX_C_SOURCE 200809L
#include <stdint.h>
#include <stdio.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static uint64_t cpu_nanoseconds(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t) != 0) _exit(2);
    return (uint64_t)t.tv_sec * 1000000000 + (uint64_t)t.tv_nsec;
}

int main(int argc, char **argv) {
    if (argc != 2 || (argv[1][0] != '1' && argv[1][0] != '2') || argv[1][1]) return 2;
    int child_count = argv[1][0] - '0';
    for (int child = 0; child < child_count; ++child) {
        pid_t pid = fork();
        if (pid < 0) return 2;
        if (pid == 0) {
            uint64_t deadline = cpu_nanoseconds() + 450000000;
            volatile uint64_t work = 0;
            while (cpu_nanoseconds() < deadline) {
                for (int step = 0; step < 10000; ++step) work += (uint64_t)step;
            }
            _exit(0);
        }
    }
    for (int child = 0; child < child_count; ++child) {
        int status;
        if (wait(&status) < 0 || !WIFEXITED(status) || WEXITSTATUS(status)) return 2;
    }
    puts("done");
    return 0;
}
