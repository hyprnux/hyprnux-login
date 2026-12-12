/* Says whether PAM_AUTHTOK is null, empty or not empty, never its value, in
 * the test container only. Each call appends "<tag> <phase> <state>" to
 * /run/hyprnux-pam-test/probe and returns PAM_IGNORE, so it changes no result.
 *   auth    optional /usr/lib/hyprnux-pam-test/probe_authtok.so tag=keyring
 *   session optional /usr/lib/hyprnux-pam-test/probe_authtok.so tag=keyring
 */
#include <security/pam_modules.h>
#include <stdio.h>
#include <string.h>

static void probe(pam_handle_t *pamh, int argc, const char **argv, const char *phase) {
    const char *tag = "-", *tok = NULL;
    for (int i = 0; i < argc; i++)
        if (strncmp(argv[i], "tag=", 4) == 0)
            tag = argv[i] + 4;
    int r = pam_get_item(pamh, PAM_AUTHTOK, (const void **)&tok);
    const char *state = r != PAM_SUCCESS ? "error" : tok == NULL ? "null" : tok[0] == 0 ? "empty" : "set";
    FILE *f = fopen("/run/hyprnux-pam-test/probe", "a");
    if (f) {
        fprintf(f, "%s %s %s\n", tag, phase, state);
        fclose(f);
    }
}

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pamh, int flags, int argc, const char **argv) {
    (void)flags;
    probe(pamh, argc, argv, "auth");
    return PAM_IGNORE;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pamh, int flags, int argc, const char **argv) {
    (void)pamh; (void)flags; (void)argc; (void)argv;
    return PAM_IGNORE;
}

PAM_EXTERN int pam_sm_open_session(pam_handle_t *pamh, int flags, int argc, const char **argv) {
    (void)flags;
    probe(pamh, argc, argv, "session");
    return PAM_IGNORE;
}

PAM_EXTERN int pam_sm_close_session(pam_handle_t *pamh, int flags, int argc, const char **argv) {
    (void)pamh; (void)flags; (void)argc; (void)argv;
    return PAM_IGNORE;
}
