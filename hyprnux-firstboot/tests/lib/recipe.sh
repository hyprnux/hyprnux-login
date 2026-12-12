#!/usr/bin/env bash
# Where this package's recipe (its PKGBUILD) is. Sourced by tests/units/test-units.sh and tests/container/sync.sh
# (never run on its own).
#
#   firstboot_recipe <firstboot package folder>
#
# prints the path of the PKGBUILD: the one in the folder itself (a build tree, where the recipe and the code are
# merged under packages/hyprnux-firstboot), else components/hyprnux-packages/hyprnux-firstboot/PKGBUILD of the
# checkout of the Hyprnux repository above the folder, found in each folder above it, nearest first (this folder
# is hyprnux-firstboot/ of the hyprnux-login component, one folder deeper than packages/hyprnux-firstboot: no
# fixed count of `..` is right everywhere). It returns 1, after a line on stderr, when there is none.

firstboot_recipe() {
    local pkg=$1 dir
    if [[ -f $pkg/PKGBUILD ]]; then
        printf '%s\n' "$pkg/PKGBUILD"
        return 0
    fi
    dir=$(cd -- "$pkg" && pwd -P) || dir=
    while [[ -n $dir && $dir != / ]]; do
        dir=${dir%/*}
        if [[ -f $dir/components/hyprnux-packages/hyprnux-firstboot/PKGBUILD ]]; then
            printf '%s\n' "$dir/components/hyprnux-packages/hyprnux-firstboot/PKGBUILD"
            return 0
        fi
    done
    echo "firstboot_recipe: no PKGBUILD for hyprnux-firstboot: it is components/hyprnux-packages/hyprnux-firstboot/PKGBUILD of a checkout of the Hyprnux repository" >&2
    return 1
}
