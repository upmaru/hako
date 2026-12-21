#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc >= 2 && strcmp(argv[1], "--echo") == 0) {
        const char *msg = argc >= 3 ? argv[2] : "ok";
        printf("%s\n", msg);
        return 0;
    }

    const char *greeting = getenv("FIXTURE_GREETING");
    if (!greeting || greeting[0] == '\0') {
        greeting = "default";
    }

    const char *fail = getenv("FAIL_PRE_START");
    if (fail && strcmp(fail, "true") == 0) {
        fprintf(stderr, "fixture_exec pre_start failing on request (greeting=%s)\n", greeting);
        return 42;
    }

    const char *marker_path = getenv("PRE_START_MARKER_PATH");
    if (!marker_path || marker_path[0] == '\0') {
        marker_path = "/tmp/fixture_exec_pre_start";
    }

    FILE *f = fopen(marker_path, "w");
    if (!f) {
        perror("fopen marker_path");
        return 1;
    }
    fprintf(f, "pre_start_ok:%s\n", greeting);
    fclose(f);

    printf("fixture_exec pre_start ok: %s\n", greeting);
    fflush(stdout);
    return 0;
}
