#!/usr/bin/env bash
# The login screen's own checks, none of them in a container: the python tests of the guard's tools and
# of greeter.files (and greeter.files itself, followed from greeter.qml), then every tests/tst_*.qml under Qt 6's
# qmltestrunner, offscreen. The container tests of the package are tests/run-tests.sh.
#
# The QML tests import the shell's components and services through links and stand-ins that point up into its
# folder, so they run in a view: a copy of the hyprnux-shell folder with this package laid over it
# (tests/greeter-view.sh), made in a scratch folder and removed with it. The shell's folder is --shell,
# $HYPRNUX_SHELL_DIR, a packages/hyprnux-shell folder beside this one or components/hyprnux-shell/hyprnux-shell
# in a checkout of the Hyprnux repository (tests/lib/shell-dir.sh).
#
# Usage: tests/run.sh [--shell DIR] [qmltestrunner args...]   e.g. tests/run.sh -functions
set -euo pipefail

tests_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
pkg_dir="$(dirname "${tests_dir}")"
runner="${QMLTESTRUNNER:-/usr/lib/qt6/bin/qmltestrunner}"
# shellcheck source=lib/shell-dir.sh
. "${tests_dir}/lib/shell-dir.sh"

shell_arg=
if [[ "${1:-}" == "--shell" ]]; then
    shell_arg="${2:?--shell needs a folder}"
    shift 2
fi
shell_dir="$(greeter_shell_dir "${pkg_dir}" "${shell_arg}")" || exit 1

if [[ ! -x "${runner}" ]]; then
    echo "ERROR: Qt 6 qmltestrunner not found at ${runner} (set QMLTESTRUNNER)" >&2
    exit 1
fi

export QT_QPA_PLATFORM=offscreen
export QML_XHR_ALLOW_FILE_READ=1
# The tools' own tests import them: no __pycache__ in the tree.
export PYTHONDONTWRITEBYTECODE=1
export HYPRNUX_SHELL_DIR="${shell_dir}"
unset WAYLAND_DISPLAY

# greeter.files is greeter.qml's closure, and every shell file in it is one hyprnux-shell guarantees.
python3 -m unittest -q "${tests_dir}/greeter/test_greeter_files.py" || exit 1
python3 "${tests_dir}/greeter/greeter_files.py" --shell "${shell_dir}" --check || exit 1
# The guard's socket rule (analyze.py); its scratch folder is under XDG_RUNTIME_DIR.
python3 -m unittest -q "${tests_dir}/greeter/test_analyze.py" || exit 1
# The guard's keyboard driver (drive.py): waits on inotify, never types for the greeter's own password question.
python3 -m unittest -q "${tests_dir}/greeter/test_drive.py" || exit 1

# tests/README.md lists every tests/tst_*.qml, no more, no less.
# (comm, from coreutils, says what only one side has: the left column is a file with no row, the right one a row
# with no file; the minimal test image has no diff.)
missing_rows="$(LC_ALL=C comm -3 <(cd "${tests_dir}" && ls tst_*.qml | LC_ALL=C sort) \
    <(grep -o '^| `tst_[^`]*\.qml`' "${tests_dir}/README.md" | sed 's/^| `//; s/`$//' | LC_ALL=C sort))"
if [[ -n "${missing_rows}" ]]; then
    echo "ERROR: tests/README.md must list exactly the tests/tst_*.qml files (left: files, right: rows):" >&2
    echo "${missing_rows}" >&2
    exit 1
fi

scratch="$(mktemp -d -p "${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}" hyprnux-login-tests.XXXXXX)"
trap 'rm -rf -- "${scratch}"' EXIT
view="${scratch}/view"
"${tests_dir}/greeter-view.sh" --shell "${shell_dir}" --no-shell-tests "${view}"
# Two tests read a file of the sibling package hyprnux-firstboot, written ../../hyprnux-firstboot/... from tests/
# (tst_wizard_value_vectors.qml: the engine's value vectors; tst_wizard_protocol.qml: its wire protocol): linked next
# to the view, as it sits next to this package in the checkout, so the path is the same in both. A package that is
# not there leaves its test to say so.
for sibling in hyprnux-firstboot; do
    if [[ -d "${pkg_dir}/../${sibling}" ]]; then
        ln -s -- "$(cd "${pkg_dir}/../${sibling}" && pwd)" "${scratch}/${sibling}"
    fi
done

# The tests that write files write into Qt's temp location, which follows TMPDIR: the scratch folder.
# Not exec: the scratch folder goes when the runner does; the exit status is the runner's.
TMPDIR="${scratch}" "${runner}" -import "${view}/tests/stubs" -input "${view}/tests" "$@"
