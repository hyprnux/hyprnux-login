/* clean-exec: runs the absolute path in argv[1], with argv[1..], under a fixed
 * environment (PATH=/usr/bin, LC_ALL=C) and nothing else.
 *
 * pam_exec hands its child the whole PAM environment, which at open_session
 * holds what the greeter sent with start_session. A dynamic program run as
 * root with it would honour LD_PRELOAD in ld.so before its own first line,
 * and bash would read BASH_ENV and exported functions. This program is
 * static and has no libc (built with -nostdlib): no dynamic loader runs and
 * no code reads the environment it receives. x86_64 only.
 *
 * Exit status 127 when argv[1] is missing, is not absolute, or cannot be run.
 */

#define SYS_execve 59
#define SYS_exit_group 231

void start_c(long *sp) __attribute__((noreturn, used));

__asm__(".text\n"
        ".globl _start\n"
        "_start:\n"
        "\txor %ebp, %ebp\n"
        "\tmov %rsp, %rdi\n"
        "\tand $-16, %rsp\n"
        "\tcall start_c\n"
        "\thlt\n");

static long sys3(long nr, long a, long b, long c)
{
    long ret;
    __asm__ volatile("syscall"
                     : "=a"(ret)
                     : "a"(nr), "D"(a), "S"(b), "d"(c)
                     : "rcx", "r11", "memory");
    return ret;
}

void start_c(long *sp)
{
    static char *const envp[] = { "PATH=/usr/bin", "LC_ALL=C", 0 };
    long argc = sp[0];
    char **argv = (char **)(sp + 1);

    if (argc >= 2 && argv[1][0] == '/')
        sys3(SYS_execve, (long)argv[1], (long)(argv + 1), (long)envp);
    for (;;)
        sys3(SYS_exit_group, 127, 0, 0);
}
