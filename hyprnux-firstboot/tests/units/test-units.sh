#!/usr/bin/env bash
# Static checks of the first-boot engine's units, the greetd and getty drop-ins
# and the PKGBUILD that installs them. It only reads files: bash and grep, no systemd,
# no docker, safe to run anywhere. One FAIL line per problem, one ok line per
# group of checks, a non-zero exit when anything failed.
#
#   packages/hyprnux-firstboot/tests/units/test-units.sh
set -euo pipefail

PKG=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
SD=$PKG/systemd
# The recipe is not in this folder when it is the hyprnux-login component's: tests/lib/recipe.sh finds it.
# shellcheck source=../lib/recipe.sh
. "$PKG/tests/lib/recipe.sh"
PKGBUILD=$(firstboot_recipe "$PKG") || exit 2
fail=0
mark=0

bad() { echo "FAIL - $1"; fail=1; }
# group <name>: prints ok when no check since the last group failed.
group() {
    if (( fail == mark )); then echo "ok   - $1"; fi
    mark=$fail
}
# active <file>: the lines that are not comments or empty.
active() { grep -vE '^[[:space:]]*([#;]|$)' "$1" || true; }
# has <file> <line>: the file holds exactly that active line.
has() { active "$1" | grep -qxF -- "$2"; }
# need <file> <line>...: each line must be there.
need() {
    local f=$1 l
    shift
    for l in "$@"; do has "$f" "$l" || bad "${f#"$PKG"/}: missing $l"; done
}

units=(hyprnux-firstboot-arm.service hyprnux-firstboot.socket hyprnux-firstboot.service
    hyprnux-firstboot-console.service hyprnux-firstboot-handover.service
    hyprnux-initramfs.path hyprnux-initramfs.service hyprnux-initramfs-resume.service
    hyprnux-resume-offset.service)
dropins=(greetd-firstboot.conf getty-tty1-firstboot.conf)

# (a) the nine units and the two drop-ins exist
missing=0
for f in "${units[@]}" "${dropins[@]}"; do
    [[ -f $SD/$f ]] || { bad "systemd/$f does not exist"; missing=1; }
done
(( missing == 0 )) || { echo "no unit to read: stopping"; exit 1; }
group "(a) the nine units and the two drop-ins exist"

# (b) no link between the engine's service and its socket, in either direction
if active "$SD/hyprnux-firstboot.service" | grep -E '^(BindsTo|PartOf|Requires|Wants)='; then
    bad "hyprnux-firstboot.service links to another unit: the engine stops its own socket"
fi
if active "$SD/hyprnux-firstboot.socket" | grep -E 'hyprnux-firstboot\.service|^Service='; then
    bad "hyprnux-firstboot.socket names the service"
fi
group "(b) no BindsTo, PartOf, Requires or Wants between the service and the socket"

# (c) the socket
need "$SD/hyprnux-firstboot.socket" SocketUser=root SocketGroup=hyprnux-greeter \
    SocketMode=0660 Accept=no ConditionPathExists=/run/hyprnux-firstboot/armed
group "(c) the socket is root's, in the greeter's group, mode 0660, one connection at a time"

# (d) the service
need "$SD/hyprnux-firstboot.service" StandardInput=socket StateDirectory=hyprnux-firstboot \
    StateDirectoryMode=0700 LimitCORE=0 NoNewPrivileges=yes
group "(d) the service reads its socket, keeps a private state folder, no core dump"

# (e) the console unit only starts on an armed machine
need "$SD/hyprnux-firstboot-console.service" ConditionPathExists=/run/hyprnux-firstboot/armed
group "(e) the console unit has the armed condition"

# (e2) greetd's failure path and the tty1 getty do not fight: the console has no
# relation to the getty (a Conflicts= between two jobs queued together lets the
# later one cancel the earlier one), and the getty skips itself while armed
if active "$SD/hyprnux-firstboot-console.service" | grep -E '^(Conflicts|After|Before|Requires|Wants|BindsTo)=.*getty'; then
    bad "hyprnux-firstboot-console.service is related to a getty: the getty's job can cancel the console's"
fi
need "$SD/greetd-firstboot.conf" OnFailure=hyprnux-firstboot-console.service
need "$SD/getty-tty1-firstboot.conf" ConditionPathExists=!/run/hyprnux-firstboot/armed
group "(e2) the console has no relation to the getty, and the getty skips itself while armed"

# (f) every program a unit runs is the engine's five commands or systemctl
engine='^(/usr/lib/hyprnux-firstboot/hyprnux-firstboot (arm|serve|console|sync-initramfs|sync-resume-offset)|/usr/bin/systemctl( .*)?)$'
for f in "${units[@]}"; do
    while IFS= read -r line; do
        [[ $line =~ $engine ]] || bad "$f: unexpected program: $line"
    done < <(active "$SD/$f" | sed -n 's/^Exec[A-Za-z]*=//p')
done
group "(f) every Exec line is the engine's arm, serve, console, sync-initramfs or sync-resume-offset, or systemctl"

# (g) the PKGBUILD installs every file of the four folders, and only files that exist
installed=$(grep -E '^[[:space:]]*install ' "$PKGBUILD" \
    | grep -oE '(^|[[:space:]])(systemd|pam\.d|sysusers\.d|preset|libalpm)/[^[:space:]"]+' \
    | sed 's/^[[:space:]]*//' || true)
for d in systemd pam.d sysusers.d preset libalpm; do
    [[ -d $PKG/$d ]] || bad "$d/ does not exist"
done
while IFS= read -r rel; do
    [[ -z $rel || -f $PKG/$rel ]] || bad "the PKGBUILD installs $rel, which does not exist"
done <<<"$installed"
for f in "$PKG"/systemd/* "$PKG"/pam.d/* "$PKG"/sysusers.d/* "$PKG"/preset/* "$PKG"/libalpm/*; do
    [[ -f $f ]] || continue
    grep -qxF -- "${f#"$PKG"/}" <<<"$installed" || bad "${f#"$PKG"/} is not installed by the PKGBUILD"
done
group "(g) the PKGBUILD installs every file of systemd/, pam.d/, sysusers.d/, preset/ and libalpm/"

# (h) the PKGBUILD refuses a git checkout, and needs libpwquality
grep -qF '/.git' "$PKGBUILD" && grep -qE '^[[:space:]]*exit 1$' "$PKGBUILD" \
    || bad "the PKGBUILD has no .git guard"
depends=$(awk '/^depends=\(/{f=1} f{print} f && /^\)|^depends=\(.*\)/{exit}' "$PKGBUILD" | grep -vE '^[[:space:]]*#' || true)
grep -qF "'libpwquality'" <<<"$depends" || bad "libpwquality is not in the PKGBUILD's depends"
group "(h) the PKGBUILD has the .git guard and depends on libpwquality"

# (h2) the PKGBUILD names the two packages other than the engine's own that it
# uses when it runs: the PAM service and render unit of hyprnux-login, and the
# keyboard list of xkeyboard-config. Neither has a version constraint (the
# stub that stands in for hyprnux-login provides it unversioned).
for dep in hyprnux-login xkeyboard-config; do
    grep -qxE "[[:space:]]*'$dep'" <<<"$depends" || bad "$dep is not in the PKGBUILD's depends, with no version"
done
group "(h2) the PKGBUILD depends on hyprnux-login and xkeyboard-config, unversioned"

# (h3) the engine runs btrfs (src/process.rs) to read the resume offset of the
# hibernation file, so btrfs-progs is a dependency, and is not commented out
grep -qxE "[[:space:]]*'btrfs-progs'" <<<"$depends" || bad "btrfs-progs is not in the PKGBUILD's depends"
group "(h3) the PKGBUILD depends on btrfs-progs"

# (i) the preset only enables units that exist
while read -r verb unit _; do
    [[ $verb == enable ]] || continue
    [[ -f $SD/$unit ]] || bad "the preset enables $unit, which is not in systemd/"
done < <(active "$PKG/preset/80-hyprnux-firstboot.preset")
group "(i) the preset enables only units that exist"

# (j) only the arming step, the socket, the initramfs path unit, the unit
# that resumes an unfinished initramfs update at boot and the unit that keeps
# the resume offset are installable
for f in "${units[@]}" "${dropins[@]}"; do
    case $f in
        hyprnux-firstboot-arm.service | hyprnux-firstboot.socket) continue ;;
        hyprnux-initramfs.path | hyprnux-initramfs-resume.service) continue ;;
        hyprnux-resume-offset.service) continue ;;
    esac
    if active "$SD/$f" | grep -qx '\[Install\]'; then bad "$f has an [Install] section"; fi
done
group "(j) no [Install] section except the arming step, the socket, the two initramfs units and the resume offset unit"

# (l) the initramfs follows the console file. The path unit starts the
# service when /etc/vconsole.conf is changed; the pacman hook runs the same
# command after Arch's own; both stop at the command's own first look (the done
# marker and the arming flag), so none of them carries a condition of its own.
IP=$SD/hyprnux-initramfs.path
IS=$SD/hyprnux-initramfs.service
IR=$SD/hyprnux-initramfs-resume.service
SYNC='/usr/lib/hyprnux-firstboot/hyprnux-firstboot sync-initramfs'
need "$IP" PathChanged=/etc/vconsole.conf Unit=hyprnux-initramfs.service WantedBy=paths.target
if active "$IP" | grep -E '^(PathModified|PathExists|PathExistsGlob|PathChanged=[^/]|DirectoryNotEmpty|Condition)'; then
    bad "hyprnux-initramfs.path watches more than the console file, or carries a condition"
fi
[[ $(active "$IP" | grep -c '^PathChanged=') == 1 ]] || bad "hyprnux-initramfs.path does not watch exactly one file"
group "(l1) the path unit watches /etc/vconsole.conf for a change, and nothing else"

need "$IS" Type=oneshot "ExecStart=$SYNC" SyslogIdentifier=hyprnux-initramfs LimitCORE=0 NoNewPrivileges=yes RequiresMountsFor=/boot \
    StartLimitIntervalSec=60 StartLimitBurst=30
grep -qE '^TimeoutStartSec=[0-9]+$' <(active "$IS") || bad "hyprnux-initramfs.service has no numeric TimeoutStartSec (the bound of a hook that waits for it)"
if active "$IS" | grep -E '^(Condition|Assert|ExecCondition|Restart=|\[Install\])'; then
    bad "hyprnux-initramfs.service has a condition, a restart or an [Install] section"
fi
# one explicit, numeric start limit (a line that came later could turn it off or back to the default)
[[ $(active "$IS" | grep -c '^StartLimitIntervalSec=') == 1 && $(active "$IS" | grep -c '^StartLimitBurst=') == 1 ]] \
    || bad "hyprnux-initramfs.service does not carry exactly one StartLimitIntervalSec= and one StartLimitBurst="
if active "$IS" | grep -E '^StartLimit(IntervalSec|Burst)=(0|infinity|)$'; then
    bad "hyprnux-initramfs.service turns its start limit off"
fi
if active "$IS" | grep -E '^(ProtectSystem|ProtectKernelModules|RestrictSUIDSGID)='; then
    bad "hyprnux-initramfs.service has a sandbox setting that dracut cannot work under (see hyprnux-firstboot.service)"
fi
group "(l2) the service runs the command once, bounded, with an explicit start limit and no condition or restart"

need "$IR" Type=oneshot ConditionPathExists=/var/lib/hyprnux-firstboot/initramfs-stale \
    "ExecStart=/usr/bin/systemctl --no-block start hyprnux-initramfs.service" WantedBy=multi-user.target
group "(l3) the boot unit starts the service only when an update was left unfinished"

# no timer, no polling: files are watched, never looked at on a schedule
if compgen -G "$SD/*.timer" >/dev/null; then bad "a .timer unit is in systemd/"; fi
for f in "$IP" "$IS" "$IR"; do
    if active "$f" | grep -E '^(OnCalendar|OnBootSec|OnStartupSec|OnUnitActiveSec|OnUnitInactiveSec|OnActiveSec)='; then
        bad "${f#"$PKG"/} has a timer setting"
    fi
done
group "(l4) no timer"

HK=$PKG/libalpm/91-hyprnux-initramfs.hook
[[ -f $HK ]] || bad "libalpm/91-hyprnux-initramfs.hook does not exist"
if [[ -f $HK ]]; then
    need "$HK" "When = PostTransaction" "Exec = $SYNC" "Type = Package" "Target = dracut" \
        "Target = usr/lib/dracut/*" "Target = usr/lib/modules/*/vmlinuz" "Target = usr/lib/modules/*/pkgbase"
    if active "$HK" | grep -E '^(AbortOnFail|NeedsTargets|Depends)|flock'; then
        bad "the hook aborts, needs targets, depends or locks: a PostTransaction hook must never hold up an update"
    fi
    [[ $(active "$HK" | grep -c '^\[Action\]$') == 1 && $(active "$HK" | grep -c '^Exec = ') == 1 ]] \
        || bad "the hook has not exactly one action"
fi
group "(l5) the hook runs the command after the transaction, on Arch's triggers, and aborts nothing"

# the hook runs after Arch's own: the names sort the same way in every locale
# pacman sorts hooks with strcmp
[[ $(printf '%s\n%s\n' 91-hyprnux-initramfs.hook 90-dracut-install.hook | LC_ALL=C sort | head -n 1) == 90-dracut-install.hook ]] \
    || bad "the hook's name sorts before 90-dracut-install.hook"
group "(l6) the hook's name sorts after 90-dracut-install.hook"

if grep -nE '/etc/pacman\.d/hooks|usr/share/libalpm/hooks/90-|tmpfiles\.d|libalpm/scripts' "$PKGBUILD"; then
    bad "the PKGBUILD installs under /etc/pacman.d/hooks, a 90-* hook, a tmpfiles.d file or a libalpm script"
fi
grep -qE '^[[:space:]]*install -Dm644 libalpm/91-hyprnux-initramfs\.hook "\$pkgdir/usr/share/libalpm/hooks/91-hyprnux-initramfs\.hook"$' "$PKGBUILD" \
    || bad "the PKGBUILD does not install the hook at /usr/share/libalpm/hooks/91-hyprnux-initramfs.hook, mode 0644"
for u in hyprnux-initramfs.path hyprnux-initramfs.service hyprnux-initramfs-resume.service; do
    grep -qE "^[[:space:]]*install -Dm644 systemd/$u \"\\\$pkgdir/usr/lib/systemd/system/$u\"\$" "$PKGBUILD" \
        || bad "the PKGBUILD does not install $u at /usr/lib/systemd/system, mode 0644"
done
group "(l7) the PKGBUILD installs the three units and the hook, touches no pacman hook of Arch's and makes no /run folder"

# the preset enables the path unit and the boot unit, and only those of the three
need "$PKG/preset/80-hyprnux-firstboot.preset" "enable hyprnux-initramfs.path" "enable hyprnux-initramfs-resume.service"
if active "$PKG/preset/80-hyprnux-firstboot.preset" | grep -qx 'enable hyprnux-initramfs.service'; then
    bad "the preset enables hyprnux-initramfs.service, which has no [Install] section"
fi
group "(l8) the preset enables the path unit and the boot unit"

# (m) the resume offset of the hibernation file is kept in step at every boot.
# The unit runs the command once, only when the kernel command line has a
# resume_offset word, the file exists and one of the two rEFInd configurations
# exists, after the swap areas and the file systems. The two configurations are
# two triggering conditions, with the | prefix: a machine started by another
# boot loader skips the unit, it does not fail it at every boot. Only
# multi-user.target waits for it (WantedBy= gives the target the
# implicit After=), at most TimeoutStartSec, which is a number of seconds and
# never 0: no Before=, no other link that pulls it in, no restart, no timer. It
# writes nothing of /sys or /proc/sys (ProtectKernelTunables=yes; the kernel is
# never told an offset, an image is only ever written at the offset the kernel
# started with) and nothing of the boot partition or the ESP but the folders of
# rEFInd (ProtectSystem=strict with those paths). There is no PrivateDevices=,
# which would hide the device node the engine looks at. The keys of [Service] are
# an exact set, and the hardening ones have exact values: a key that is added or a
# value that is widened turns this red.
RO=$SD/hyprnux-resume-offset.service
need "$RO" Type=oneshot "ExecStart=/usr/lib/hyprnux-firstboot/hyprnux-firstboot sync-resume-offset" \
    SyslogIdentifier=hyprnux-resume-offset ConditionKernelCommandLine=resume_offset \
    ConditionPathExists=/swap/swapfile After="swap.target local-fs.target" WantedBy=multi-user.target \
    "ConditionPathExists=|/boot/EFI/refind/refind.conf" "ConditionPathExists=|/efi/EFI/refind/refind.conf" \
    LimitCORE=0 NoNewPrivileges=yes PrivateTmp=yes ProtectSystem=strict \
    "ReadWritePaths=-/boot/EFI/refind -/boot/EFI/BOOT -/efi/EFI/refind" \
    ProtectHome=yes ProtectKernelTunables=yes ProtectKernelModules=yes ProtectKernelLogs=yes \
    ProtectControlGroups=yes \
    LockPersonality=yes RestrictSUIDSGID=yes RestrictNamespaces=yes RestrictRealtime=yes \
    CapabilityBoundingSet=CAP_SYS_ADMIN SystemCallArchitectures=native \
    "RestrictAddressFamilies=AF_UNIX AF_NETLINK" UMask=0077
# The conditions of the unit are exactly these four, none other and none less: without the |
# prefix the unit would need both configurations and be skipped on every machine, and one more
# triggering line would let it start on a machine that has neither (the copy at EFI/BOOT is not
# one: the command reads it only beside the configuration of rEFInd's own folder).
want_conditions=$(printf '%s\n' ConditionKernelCommandLine=resume_offset ConditionPathExists=/swap/swapfile \
    "ConditionPathExists=|/boot/EFI/refind/refind.conf" "ConditionPathExists=|/efi/EFI/refind/refind.conf" | sort)
have_conditions=$({ active "$RO" | grep -E '^[[:space:]]*(Condition|Assert)' || true; } | sort)
[[ $have_conditions == "$want_conditions" ]] \
    || bad "hyprnux-resume-offset.service: the conditions are not exactly the expected four (found: $(tr '\n' ' ' <<<"$have_conditions"))"
grep -qE '^TimeoutStartSec=[1-9][0-9]*$' <(active "$RO") || bad "hyprnux-resume-offset.service has no TimeoutStartSec of a number of seconds above 0 (0 is no timeout)"
if active "$RO" | grep -E '^(Before|Requires|RequiredBy|Wants|BindsTo|PartOf|Upholds|UpheldBy|Restart|OnFailure|ExecCondition|Assert)'; then
    bad "hyprnux-resume-offset.service orders before, pulls in, relates to or restarts something"
fi
if active "$RO" | grep -E '^(PrivateDevices|ReadOnlyPaths|InaccessiblePaths|OnCalendar|OnBootSec|OnUnitActiveSec)='; then
    bad "hyprnux-resume-offset.service has a setting that would hide the device node or a folder of rEFInd from it, or a timer"
fi
# ProtectKernelTunables is there once, with the value yes and no other: the unit holds no write to /sys.
[[ $(active "$RO" | grep -c '^ProtectKernelTunables=') == 1 ]] \
    || bad "hyprnux-resume-offset.service has not exactly one ProtectKernelTunables= line"
# The keys of [Service], each once: exactly this set.
service_keys=(Type ExecStart SyslogIdentifier TimeoutStartSec LimitCORE NoNewPrivileges PrivateTmp
    ProtectSystem ReadWritePaths ProtectHome ProtectKernelTunables ProtectKernelModules ProtectKernelLogs
    ProtectControlGroups LockPersonality RestrictSUIDSGID RestrictNamespaces RestrictRealtime
    CapabilityBoundingSet SystemCallArchitectures RestrictAddressFamilies UMask)
want=$(printf '%s\n' "${service_keys[@]}" | sort)
have=$(active "$RO" | awk '/^\[/ { section = $0; next } section == "[Service]" { sub(/=.*/, ""); print }' | sort)
[[ $have == "$want" ]] || bad "hyprnux-resume-offset.service: the keys of [Service] are not exactly the expected ones (found: $(tr '\n' ' ' <<<"$have"))"
[[ $(active "$RO" | grep -c '^After=') == 1 ]] || bad "hyprnux-resume-offset.service has not exactly one After= line"
grep -qE '^[[:space:]]*install -Dm644 systemd/hyprnux-resume-offset\.service "\$pkgdir/usr/lib/systemd/system/hyprnux-resume-offset\.service"$' "$PKGBUILD" \
    || bad "the PKGBUILD does not install hyprnux-resume-offset.service at /usr/lib/systemd/system, mode 0644"
need "$PKG/preset/80-hyprnux-firstboot.preset" "enable hyprnux-resume-offset.service"
group "(m) the resume offset unit runs the command once at boot on a machine with rEFInd's configuration, writes the folders of rEFInd only (ProtectKernelTunables=yes), and is enabled by the preset"

# (l9) the real-systemd test of the initramfs units runs in a VM of the bench, never in a container: the
# container forms are retired (a privileged one reached the host's console; an unprivileged one needs the
# host's cgroup tree). So path.sh holds only its refusal, and no script of that test starts a container,
# binds /sys or /sys/fs/cgroup, or asks for a privilege, a device or a capability
PT="$PKG/tests/container/path.sh"
if [[ ! -f $PT ]]; then
    bad "tests/container/path.sh does not exist"
else
    code() { grep -vE '^[[:space:]]*(#|$)' "$1" || true; }
    [[ $(code "$PT" | wc -l) == 2 && $(code "$PT" | head -n 1) == echo\ * && $(code "$PT" | tail -n 1) == 'exit 2' ]] \
        || bad "path.sh is not only its refusal (an echo, then exit 2): it must not start anything"
    for f in "$PKG"/tests/container/path*.sh; do
        body=$(code "$f")
        if grep -qE -- '--privileged|--cap-add|--device|--volume|--mount|--security-opt|--pid[= ]|--net(work)?[= ]host|(^|[[:space:]])-v[[:space:]=]*[^[:space:]]|/sys/fs/cgroup|cgroupns|(^|[[:space:]])(docker|podman)[[:space:]]+(run|create|exec)|nspawn' <<<"$body"; then
            bad "$(basename "$f") starts a container, binds a host path or asks for a privilege: the real-systemd test belongs to the VM bench"
        fi
    done
fi
group "(l9) nothing of the real-systemd test starts a container or binds the host's /sys or cgroup tree"

if (( fail )); then echo "== some checks FAILED"; exit 1; fi
echo "== all checks passed"
