/* Test only: pam_start_confdir on SERVICE in CONFDIR, as the lock screen
 * starts its stacks, then pam_authenticate when asked (every prompt gets a
 * conversation error). Prints "start <code>" and "auth <code>". */
#include <security/pam_appl.h>
#include <stdio.h>
#include <string.h>

static int conv(int n, const struct pam_message **msg, struct pam_response **resp, void *data)
{
    (void)n;
    (void)msg;
    (void)resp;
    (void)data;
    return PAM_CONV_ERR;
}

int main(int argc, char **argv)
{
    struct pam_conv c = { conv, NULL };
    pam_handle_t *h = NULL;
    int rc;

    if (argc != 4 && !(argc == 5 && strcmp(argv[4], "auth") == 0)) {
        fprintf(stderr, "usage: confdir_start CONFDIR SERVICE USER [auth]\n");
        return 2;
    }
    rc = pam_start_confdir(argv[2], argv[3], &c, argv[1], &h);
    printf("start %d\n", rc);
    if (rc != PAM_SUCCESS)
        return 1;
    if (argc == 5) {
        rc = pam_authenticate(h, 0);
        printf("auth %d\n", rc);
    }
    pam_end(h, rc);
    return 0;
}
