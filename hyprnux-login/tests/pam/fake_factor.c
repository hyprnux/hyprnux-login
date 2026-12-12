/* A stand-in for a factor module (pam_gaze, pam_fprintd, pam_u2f) in the
 * test container only. Each call is written to /run/hyprnux-pam-test/calls
 * as "<name> <user>", and the result is the word in
 * /run/hyprnux-pam-test/<name>.rc: success, ignore, unavail, maxtries, unknown
 * (PAM_USER_UNKNOWN) or err (err when the file is missing). It never sets
 * PAM_AUTHTOK.
 *   auth [...] /usr/lib/hyprnux-pam-test/fake_factor.so name=face
 */
#include <security/pam_modules.h>
#include <stdio.h>
#include <string.h>

#define DIR "/run/hyprnux-pam-test/"

static const char *arg(int argc, const char **argv, const char *key) {
    size_t n = strlen(key);
    for (int i = 0; i < argc; i++)
        if (strncmp(argv[i], key, n) == 0 && argv[i][n] == '=')
            return argv[i] + n + 1;
    return NULL;
}

PAM_EXTERN int pam_sm_authenticate(pam_handle_t *pamh, int flags, int argc, const char **argv) {
    (void)flags;
    const char *name = arg(argc, argv, "name"), *user = NULL;
    char path[256], word[32] = "";
    if (!name || strchr(name, '/') || strlen(name) > 64)
        return PAM_SERVICE_ERR;
    pam_get_item(pamh, PAM_USER, (const void **)&user);
    FILE *f = fopen(DIR "calls", "a");
    if (f) {
        fprintf(f, "%s %s\n", name, user ? user : "-");
        fclose(f);
    }
    snprintf(path, sizeof path, DIR "%s.rc", name);
    f = fopen(path, "r");
    if (f) {
        if (!fgets(word, sizeof word, f))
            word[0] = 0;
        fclose(f);
    }
    word[strcspn(word, "\n")] = 0;
    if (strcmp(word, "success") == 0) return PAM_SUCCESS;
    if (strcmp(word, "ignore") == 0) return PAM_IGNORE;
    if (strcmp(word, "unavail") == 0) return PAM_AUTHINFO_UNAVAIL;
    if (strcmp(word, "maxtries") == 0) return PAM_MAXTRIES;
    if (strcmp(word, "unknown") == 0) return PAM_USER_UNKNOWN;
    return PAM_AUTH_ERR;
}

PAM_EXTERN int pam_sm_setcred(pam_handle_t *pamh, int flags, int argc, const char **argv) {
    (void)pamh; (void)flags; (void)argc; (void)argv;
    return PAM_SUCCESS;
}
