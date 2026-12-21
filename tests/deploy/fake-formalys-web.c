/* Static wrapper so signed-update tests can ship an ELF formalys-web.
 * The Python test double lives beside the kit or at FORMALYS_FAKE_PY.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static const char *fake_py(void) {
    const char *env = getenv("FORMALYS_FAKE_PY");
    if (env && env[0]) {
        return env;
    }
    return NULL;
}

int main(int argc, char **argv) {
    const char *script = fake_py();
    char **args;
    int i;
    if (!script) {
        fprintf(stderr, "FORMALYS_FAKE_PY is not set\n");
        return 1;
    }
    args = calloc((size_t)argc + 2, sizeof(char *));
    if (!args) {
        return 1;
    }
    args[0] = "python3";
    args[1] = (char *)script;
    for (i = 1; i < argc; i++) {
        args[i + 1] = argv[i];
    }
    args[argc + 1] = NULL;
    setenv("FORMALYS_FAKE_EXE", argv[0], 1);
    execvp("python3", args);
    perror("python3");
    return 1;
}
