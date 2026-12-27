#!/usr/bin/env bash
# One-shot privileged host telemetry setup (designed to run under a single sudo call).
# Installs the powercap RAPL udev rule and/or persistent systemd resctrl mount.
set -euo pipefail

rapl_rule="/etc/udev/rules.d/99-rapl-read.rules"
resctrl_unit="/etc/systemd/system/sys-fs-resctrl.mount"
group="$(id -gn "${SUDO_USER:-$USER}")"
do_rapl=0
do_resctrl=0
dry_run=0

while (($#)); do
    case "$1" in
        --rapl) do_rapl=1; shift ;;
        --resctrl) do_resctrl=1; shift ;;
        --group) (($# >= 2)) || { echo "--group requires a name" >&2; exit 2; }; group=$2; shift 2 ;;
        --dry-run) dry_run=1; shift ;;
        -h|--help)
            echo "Usage: scripts/setup-host-telemetry.sh [--rapl] [--resctrl] [--group NAME] [--dry-run]"
            exit 0
            ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done

if (( ! do_rapl && ! do_resctrl )); then
    echo "Nothing to do (pass --rapl and/or --resctrl)." >&2
    exit 2
fi

if (( do_rapl )); then
    rule_text="# Managed by Visualis (scripts/setup-host-telemetry.sh)
ACTION==\"add|change\", SUBSYSTEM==\"powercap\", KERNEL==\"intel-rapl:*\", RUN+=\"/bin/sh -c 'chgrp ${group} /sys%p/energy_uj && chmod 0440 /sys%p/energy_uj'\""
    if (( dry_run )); then
        printf '[dry-run] write %s:\n%s\n' "$rapl_rule" "$rule_text"
        echo '[dry-run] udevadm control --reload-rules && udevadm trigger --subsystem-match=powercap --action=change && udevadm settle'
    else
        printf '%s\n' "$rule_text" > "$rapl_rule"
        udevadm control --reload-rules
        udevadm trigger --subsystem-match=powercap --action=change
        udevadm settle
        echo "OK   Installed $rapl_rule (group=$group)"
    fi
fi

if (( do_resctrl )); then
    unit_text='# Managed by Visualis (scripts/setup-host-telemetry.sh)
[Unit]
Description=Linux resctrl filesystem (Visualis L3 cache and memory bandwidth monitoring)
ConditionPathExists=/sys/fs/resctrl
DefaultDependencies=no
Before=local-fs.target

[Mount]
What=resctrl
Where=/sys/fs/resctrl
Type=resctrl
Options=defaults

[Install]
WantedBy=local-fs.target'
    if (( dry_run )); then
        printf '[dry-run] write %s:\n%s\n' "$resctrl_unit" "$unit_text"
        echo '[dry-run] systemctl daemon-reload && systemctl enable sys-fs-resctrl.mount && systemctl start sys-fs-resctrl.mount'
    else
        printf '%s\n' "$unit_text" > "$resctrl_unit"
        systemctl daemon-reload
        systemctl enable sys-fs-resctrl.mount
        systemctl start sys-fs-resctrl.mount
        if [[ -d /sys/fs/resctrl/mon_data ]]; then
            echo "OK   Installed, enabled and mounted /sys/fs/resctrl ($resctrl_unit)"
        elif [[ ! -d /sys/fs/resctrl ]]; then
            echo "WARN Installed and enabled $resctrl_unit, but /sys/fs/resctrl does not exist on this host/kernel (mount skipped)." >&2
        else
            echo "WARN Installed and enabled $resctrl_unit, but /sys/fs/resctrl/mon_data is not mounted (check: systemctl status sys-fs-resctrl.mount)." >&2
        fi
    fi
fi
