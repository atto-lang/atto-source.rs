#include <stdint.h>
#include <stdio.h>
#include <unistd.h>
#include <sys/wait.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>

#ifdef JAVA_GUEST
extern int64_t atto_guest(int64_t, int64_t);
#define evaluate atto_guest
#else
extern int64_t evaluate(int64_t, int64_t);
#endif

// Use a child for each expected overflow. Reject ordinary crashes and timeouts.
static int overflow(int64_t x, int64_t y) {
    int fd[2], status;
    if (pipe(fd)) return 0;
    pid_t child = fork();
    if (child < 0) return 0;
    if (child == 0) {
        close(fd[0]);
        if (dup2(fd[1], 1) < 0 || dup2(fd[1], 2) < 0) _exit(111);
        close(fd[1]);
        alarm(2);
        (void)evaluate(x, y);
        _exit(112);
    }
    close(fd[1]);
    if (waitpid(child, &status, 0) != child) return 0;
    char buf[128] = {0};
    ssize_t n = read(fd[0], buf, sizeof buf);
    close(fd[0]);
#ifdef JAVA_GUEST
    const char msg[] = "ORES_I64_OVERFLOW\n";
    return WIFEXITED(status) && WEXITSTATUS(status) == 70 &&
        n == (ssize_t)sizeof(msg)-1 && !memcmp(buf, msg, sizeof(msg)-1);
#else
    return WIFSIGNALED(status) && WTERMSIG(status) == SIGILL && n == 0;
#endif
}

int main(void) {
    const int64_t values[] = {0,1,2,99,100,1000,INT32_MAX,INT64_MAX/2,INT64_MAX/2+1,INT64_MAX-1,INT64_MAX};
    unsigned good = 0, over = 0;
    for (size_t i=0; i<sizeof values/sizeof *values; ++i) {
        for (size_t j=0; j<sizeof values/sizeof *values; ++j) {
            int64_t x=values[i], y=values[j];
            if (x <= INT64_MAX-y) {
                if (evaluate(x,y) != x+y) return 1;
                ++good;
            } else {
                if (!overflow(x,y)) return 2;
                ++over;
            }
        }
    }
    printf("count addition values=%u overflow=%u\n", good, over);
    return good && over && good+over==121 ? 0 : 3;
}
