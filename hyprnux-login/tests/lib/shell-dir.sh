#!/usr/bin/env bash
# Where the hyprnux-shell folder the login screen borrows from is. Sourced by tests/run.sh,
# tests/greeter-view.sh and tests/run-tests.sh (never run on its own).
#
#   greeter_shell_dir <login package folder> [<folder given with --shell>]
#
# prints, in this order, the first of: the folder given; $HYPRNUX_SHELL_DIR; a packages/hyprnux-shell
# folder or a components/hyprnux-shell/hyprnux-shell folder, found in each folder above this package, nearest
# first (this package is packages/hyprnux-login of a Hyprnux checkout or of a build tree, or hyprnux-login/ of
# the hyprnux-login component, which sits at components/hyprnux-login of such a checkout: one folder deeper, so
# no fixed count of `..` is right everywhere); the installed /usr/share/hyprnux/shell.
# A folder counts only when it holds greeter-export.files (the list hyprnux-shell guarantees).
# Nothing here reads the shell's folder by a path of the package: the package itself never does.

greeter_shell_dir() {
    local login=$1 want=${2:-${HYPRNUX_SHELL_DIR:-}} top c
    if [[ -n $want ]]; then
        if [[ ! -f $want/greeter-export.files ]]; then
            echo "greeter_shell_dir: $want holds no greeter-export.files (the hyprnux-shell folder, or its installed /usr/share/hyprnux/shell)" >&2
            return 1
        fi
        (cd -- "$want" && pwd)
        return 0
    fi
    top=$(cd -- "$login" && pwd -P) || top=
    while [[ -n $top && $top != / ]]; do
        top=${top%/*}
        for c in "$top/packages/hyprnux-shell" "$top/components/hyprnux-shell/hyprnux-shell"; do
            if [[ -f $c/greeter-export.files ]]; then
                printf '%s\n' "$c"
                return 0
            fi
        done
    done
    if [[ -f /usr/share/hyprnux/shell/greeter-export.files ]]; then
        printf '%s\n' /usr/share/hyprnux/shell
        return 0
    fi
    echo "greeter_shell_dir: no hyprnux-shell folder found: pass --shell DIR or set HYPRNUX_SHELL_DIR" >&2
    return 1
}
