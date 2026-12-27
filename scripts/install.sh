#!/usr/bin/env bash
# Install or update Visualis on a Linux systemd compute host.
set -euo pipefail

die() { printf 'Error: %s\n' "$*" >&2; exit 1; }
usage() {
    cat <<'EOF'
Usage: scripts/install.sh [--bind IP:PORT] [--no-linger]

Install visualis-source, the protocol validator, operator CLI and producer skill.
On first install, the default listener is 0.0.0.0:8790.
Choose another listener interactively or pass --bind. On updates,
preserve the existing listener, token and spool. Run as the experiment user,
not root. The central server is not installed or configured by this script.
EOF
}

bind_arg=
linger=1
while (($#)); do
    case "$1" in
        --bind) (($# >= 2)) || die "--bind requires IP:PORT"; bind_arg=$2; shift 2 ;;
        --no-linger) linger=0; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown argument: $1" ;;
    esac
done
[[ $(uname -s) == Linux ]] || die "Linux with systemd is required"
(( EUID != 0 )) || die "run as the experiment user, not root"
for cmd in cargo systemctl curl install mktemp openssl; do
    command -v "$cmd" >/dev/null || die "missing command: $cmd"
done
systemctl --user show-environment >/dev/null || die "systemd user manager is unavailable; log in as the experiment user"
if systemctl is-active --quiet visualis-source.service; then
    die "a system-wide visualis-source service is already running; do not install a second consumer"
fi

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
config_dir="$HOME/.config/visualis"
config="$config_dir/source.env"
unit_dir="$HOME/.config/systemd/user"
unit="$unit_dir/visualis-source.service"
bin_dir="$HOME/.local/bin"
share="$HOME/.local/share/visualis"
spool="$HOME/.local/share/visualis/spool"
fresh=0
read_setting() {
    # Never source a service environment file as shell code.
    local key=$1 value
    value=$(sed -n "s/^$key=//p" "$config")
    [[ -n $value && $value != *$'\n'* ]] || die "missing or duplicate $key in $config"
    printf '%s' "$value"
}
read_optional_setting() {
    local key=$1 value
    value=$(sed -n "s/^$key=//p" "$config") || return 1
    [[ -n $value ]] || return 1
    [[ $value != *$'\n'* ]] || die "duplicate $key in $config"
    printf '%s' "$value"
}
detect_resctrl() {
    # Sets detected_resctrl_dir and detected_resctrl_kind ("native" or "mounted:<fstype>").
    detected_resctrl_dir=
    detected_resctrl_kind=
    if [[ -d /sys/fs/resctrl/mon_data ]]; then
        detected_resctrl_dir="/sys/fs/resctrl"
        detected_resctrl_kind="native"
        return 0
    fi
    local target source fstype
    if command -v findmnt >/dev/null 2>&1; then
        while read -r target source fstype; do
            [[ -n $target && -d "$target/mon_data" && $fstype != autofs ]] || continue
            if [[ $source == resctrl || $fstype == resctrl || $target == */resctrl ]]; then
                detected_resctrl_dir="$target"
                if [[ $fstype == resctrl ]]; then
                    detected_resctrl_kind="native"
                else
                    detected_resctrl_kind="mounted:${fstype:-unknown}"
                fi
                return 0
            fi
        done < <(findmnt -rn -o TARGET,SOURCE,FSTYPE 2>/dev/null || true)
    fi
    if [[ -d /mnt/resctrl/mon_data ]]; then
        detected_resctrl_dir="/mnt/resctrl"
        detected_resctrl_kind="mounted"
        return 0
    fi
    return 1
}
resctrl_has_data() {
    local root=$1 mon="$1/mon_data" file data
    [[ -d $mon ]] || mon="$root"
    for file in "$mon"/mon_L3_*/llc_occupancy "$mon"/mon_L3_*/mbm_total_bytes; do
        [[ -r $file ]] || continue
        data=$(tr -d '\0\r\n ' < "$file" 2>/dev/null || true)
        [[ -n $data ]] && return 0
    done
    return 1
}
check_bind() {
    local address=$1 port
    [[ $address =~ ^([0-9.]+|\[[0-9a-fA-F:]+\]):([0-9]{1,5})$ ]] || die "use a numeric IP:PORT (IPv6 in brackets)"
    port=${BASH_REMATCH[2]}
    (( 10#$port >= 1 && 10#$port <= 65535 )) || die "invalid port"
}

detected_resctrl_dir=
detected_resctrl_kind=
if detect_resctrl; then
    printf 'Detected %s resctrl at %s\n' "$detected_resctrl_kind" "$detected_resctrl_dir"
    if ! resctrl_has_data "$detected_resctrl_dir"; then
        printf 'Warning: %s is present, but counter files read empty (0 bytes).' "$detected_resctrl_dir" >&2
        if [[ $detected_resctrl_kind == mounted:virtiofs ]]; then
            printf ' On the host, configure virtiofsd with --cache=never for resctrl pseudo-files.' >&2
        fi
        printf '\n' >&2
    fi
fi

configured_resctrl_dir=
if [[ -f $config ]]; then
    spool=$(read_setting VISUALIS_SPOOL)
    bind=$(read_setting VISUALIS_SOURCE_BIND)
    token=$(read_setting VISUALIS_SOURCE_TOKEN)
    configured_resctrl_dir=$(read_optional_setting VISUALIS_RESCTRL_DIR || true)
    [[ -z $bind_arg || $bind_arg == "$bind" ]] || die "existing listener is $bind; edit the service configuration explicitly to change it"
    [[ $spool == /* && $spool != *$'\r'* ]] || die "VISUALIS_SPOOL must be an absolute unquoted path"
    [[ -z $configured_resctrl_dir || ( $configured_resctrl_dir == /* && $configured_resctrl_dir != *$'\r'* ) ]] || die "VISUALIS_RESCTRL_DIR must be an absolute unquoted path"
    [[ ${#token} -ge 32 && ${#token} -le 256 && $token != *[![:graph:]]* ]] || die "invalid existing source token"
    unset token
    [[ -d $spool && -w $spool ]] || die "existing spool is missing or not writable: $spool"
else
    [[ ! -e $config && ! -L $config ]] || die "unexpected configuration path: $config"
    fresh=1
    bind=$bind_arg
    if [[ -z $bind && -t 0 ]]; then
        printf 'Choose the listener reachable from the central server.\n'
        choices=("0.0.0.0:8790 (all IPv4 interfaces)")
        if command -v ip >/dev/null; then
            while read -r interface state addresses; do
                [[ $state == UP && $interface != lo ]] || continue
                read -ra interface_addresses <<< "$addresses"
                for address in "${interface_addresses[@]}"; do
                    address=${address%/*}
                    case "$address" in
                        127.*|::1|fe80:*|0.0.0.0|::) continue ;;
                        *:*) address="[$address]" ;;
                    esac
                    choices+=("$address:8790 ($interface)")
                done
            done < <(ip -brief address show up)
        fi
        choices+=("127.0.0.1:8790 (localhost)" "Custom IP:PORT")
        for index in "${!choices[@]}"; do
            printf '%d) %s\n' "$((index + 1))" "${choices[index]}"
        done
        while read -r -p 'Listener number [1]: ' selection; do
            selection=${selection:-1}
            if [[ ! $selection =~ ^[1-9][0-9]{0,5}$ ]] || (( selection > ${#choices[@]} )); then
                printf 'Choose a number from the list.\n' >&2
                continue
            fi
            choice=${choices[selection-1]}
            if [[ $choice == "Custom IP:PORT" ]]; then
                read -r -p 'Listener (IP:PORT): ' bind
            else
                bind=${choice%% *}
            fi
            break
        done
        [[ -n $bind ]] || die "no listener selected"
    fi
    bind=${bind:-0.0.0.0:8790}
fi
check_bind "$bind"
health_bind=$bind
case "$bind" in
    0.0.0.0:*) health_bind="127.0.0.1:${bind##*:}" ;;
    '[::]:'*) health_bind="[::1]:${bind##*:}" ;;
esac

printf 'Building source and protocol validator (locked release)...\n'
cargo build --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target" --release --locked -p visualis-source -p visualis-protocol

umask 077
mkdir -p -- "$config_dir" "$unit_dir" "$bin_dir"
if (( fresh )); then
    mkdir -p -- "$spool"
    (
        set -o noclobber
        printf 'VISUALIS_SPOOL=%s\nVISUALIS_SOURCE_BIND=%s\nVISUALIS_SOURCE_TOKEN=%s\nVISUALIS_HOST_MONITOR_SECONDS=30\n' \
            "$spool" "$bind" "$(openssl rand -hex 32)" > "$config"
        if [[ -n $detected_resctrl_dir ]]; then
            printf 'VISUALIS_RESCTRL_DIR=%s\n' "$detected_resctrl_dir" >> "$config"
        fi
    )
elif [[ -z $configured_resctrl_dir && -n $detected_resctrl_dir ]]; then
    printf 'VISUALIS_RESCTRL_DIR=%s\n' "$detected_resctrl_dir" >> "$config"
fi
chmod 600 "$config"

# Replace executables atomically, retaining configuration and pending files.
install_binary() {
    local source=$1 name=$2 tmp
    tmp=$(mktemp "$bin_dir/.$name.XXXXXXXX")
    if ! install -m 755 "$source" "$tmp" || ! mv -f -- "$tmp" "$bin_dir/$name"; then
        rm -f -- "$tmp"
        die "could not install $name"
    fi
}
install_binary "$repo/target/release/visualis-source" visualis-source
install_binary "$repo/target/release/visualis-protocol" visualis-protocol
install_binary "$repo/scripts/visualis" visualis

# Install the skill with its versioned protocol and supporting files.
mkdir -p "$share/skills/visualis" "$share/protocol"
cp -R "$repo/protocol/." "$share/protocol/"
cp -R "$repo/skills/visualis/." "$share/skills/visualis/"
for location in .agents .claude .gemini/config; do
    mkdir -p "$HOME/$location/skills/visualis"
    cp -R "$repo/skills/visualis/." "$HOME/$location/skills/visualis/"
done

if [[ ! -e $unit && ! -L $unit ]]; then
    (
        set -o noclobber
        cat > "$unit" <<'EOF'
[Unit]
Description=Visualis Source
After=network-online.target

[Service]
Type=simple
EnvironmentFile=%h/.config/visualis/source.env
ExecStart=%h/.local/bin/visualis-source
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
    )
else
    # Keep operator overrides, but refuse to update an unrelated unit.
    grep -Fxq 'EnvironmentFile=%h/.config/visualis/source.env' "$unit" \
        && grep -Fxq 'ExecStart=%h/.local/bin/visualis-source' "$unit" \
        || die "existing unit uses a different configuration or executable: $unit"
fi

systemctl --user daemon-reload
systemctl --user enable visualis-source.service
systemctl --user restart visualis-source.service
healthy=0
for ((i=0;i<20;i++)); do
    if systemctl --user is-active --quiet visualis-source.service \
        && curl --noproxy '*' --fail --silent --max-time 2 "http://$health_bind/health" >/dev/null; then
        healthy=1; break
    fi
    sleep 1
done
if (( ! healthy )); then
    journalctl --user -u visualis-source.service -n 30 --no-pager >&2 || true
    die "service health check failed"
fi

if (( linger )); then
    if [[ $(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null || true) != yes ]]; then
        if ! loginctl enable-linger "$(id -un)" 2>/dev/null; then
            if [[ -t 0 ]] && command -v sudo >/dev/null; then
                sudo loginctl enable-linger "$(id -un)" || printf 'Warning: could not enable linger.\n' >&2
            else
                printf 'Warning: linger not enabled; run sudo loginctl enable-linger %s if needed.\n' "$(id -un)" >&2
            fi
        fi
    fi
fi

printf '\nVisualis installed and healthy.\nListener: %s\nSpool: %s\nConfiguration: %s\n' "$bind" "$spool" "$config"
if [[ $bind == 0.0.0.0:* || $bind == '[::]:'* ]]; then
    printf 'Register the host address reachable from the central server, using port %s.\n' "${bind##*:}"
else
    printf 'Source URL: http://%s\nRegister this URL in the central Visualis Sources page if not already registered.\n' "$bind"
fi
printf 'Read the token privately with: sed -n '\''s/^VISUALIS_SOURCE_TOKEN=//p'\'' %q\n' "$config"
if [[ $bind == 127.* || $bind == '[::1]:'* ]]; then
    printf 'Warning: loopback listener is not reachable from a remote central server.\n' >&2
fi

printf '\n'
"$bin_dir/visualis" doctor
printf '\nRun visualis --skill to read the producer instructions.\n'
