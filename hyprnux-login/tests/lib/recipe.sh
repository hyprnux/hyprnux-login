#!/usr/bin/env bash
# Where this package's recipe (its PKGBUILD) is. Sourced by tests/run-tests.sh and tests/check-greeter-files.sh
# (never run on its own).
#
#   login_recipe <login package folder>
#
# prints the path of the PKGBUILD: the one in the folder itself (a build tree, where the recipe and the code are
# merged under packages/hyprnux-login), else components/hyprnux-packages/hyprnux-login/PKGBUILD of the checkout
# of the Hyprnux repository above the folder, found in each folder above it, nearest first (this folder is
# hyprnux-login/ of the hyprnux-login component, one folder deeper than packages/hyprnux-login: no fixed count of
# `..` is right everywhere). It returns 1, after a line on stderr, when there is none.

login_recipe() {
    local login=$1 dir
    if [[ -f $login/PKGBUILD ]]; then
        printf '%s\n' "$login/PKGBUILD"
        return 0
    fi
    dir=$(cd -- "$login" && pwd -P) || dir=
    while [[ -n $dir && $dir != / ]]; do
        dir=${dir%/*}
        if [[ -f $dir/components/hyprnux-packages/hyprnux-login/PKGBUILD ]]; then
            printf '%s\n' "$dir/components/hyprnux-packages/hyprnux-login/PKGBUILD"
            return 0
        fi
    done
    echo "login_recipe: no PKGBUILD for hyprnux-login: it is components/hyprnux-packages/hyprnux-login/PKGBUILD of a checkout of the Hyprnux repository" >&2
    return 1
}
