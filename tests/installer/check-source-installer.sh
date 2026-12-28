#!/usr/bin/env bash
# Exercise installer control flow without a real service or a Rust build.
set -euo pipefail
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir -p "$tmp/repo/scripts" "$tmp/mock" "$tmp/home"
cp "$repo/scripts/install.sh" "$repo/scripts/visualis" "$tmp/repo/scripts/"
cp -R "$repo/skills" "$repo/protocol" "$tmp/repo/"
touch "$tmp/repo/Cargo.toml"
export HOME="$tmp/home" PATH="$tmp/mock:$PATH"
export MOCK_RESTART_LOG="$tmp/restarts"
cat > "$tmp/mock/cargo" <<'EOF'
#!/usr/bin/env bash
set -eu
while (($#)); do
    if [[ $1 == --target-dir ]]; then
        mkdir -p "$2/release"
        printf '#!/bin/sh\nexit 0\n' > "$2/release/visualis-source"
        printf '#!/bin/sh\nexit 0\n' > "$2/release/visualis-protocol"
        exit 0
    fi
    shift
done
exit 1
EOF
cat > "$tmp/mock/systemctl" <<'EOF'
#!/usr/bin/env bash
if [[ $1 == is-active ]]; then exit 3; fi
if [[ $* == '--user restart visualis-source.service' ]]; then echo restart >> "$MOCK_RESTART_LOG"; fi
exit 0
EOF
cat > "$tmp/mock/curl" <<'EOF'
#!/usr/bin/env bash
case "${*: -1}" in
    http://0.0.0.0:*|http://\[::\]:*) exit 1 ;;
esac
EOF
cat > "$tmp/mock/ip" <<'EOF'
#!/usr/bin/env bash
cat <<'ADDRESSES'
lo               UNKNOWN        127.0.0.1/8 ::1/128
ens18            UP             192.168.1.100/24
ens19            UP             192.168.100.100/24 fe80::1/64
ens20            UP             192.168.3.53/24
wlan0            DOWN
docker0          DOWN           172.17.0.1/16
ADDRESSES
EOF
chmod +x "$tmp/mock/"*
installer="$tmp/repo/scripts/install.sh"
bash -n "$installer"
bash "$installer" --help >/dev/null
if bash "$installer" --bind 127.0.0.1:0 --no-linger </dev/null; then exit 1; fi
bash "$installer" --bind 127.0.0.1:8790 --no-linger >"$tmp/output"
config="$HOME/.config/visualis/source.env"
[[ -x $HOME/.local/bin/visualis-source ]]
[[ -x $HOME/.local/bin/visualis-protocol ]]
cli="$HOME/.local/bin/visualis"
[[ -x $cli ]]
"$cli" --skill | cmp - "$repo/skills/visualis/SKILL.md"
"$cli" doctor
"$cli" validate example.json
[[ -f $HOME/.local/share/visualis/protocol/README.md ]]
for location in .agents .claude .gemini/config; do
    cmp "$repo/skills/visualis/SKILL.md" "$HOME/$location/skills/visualis/SKILL.md"
done
[[ -f $HOME/.config/systemd/user/visualis-source.service ]]
[[ $(stat -c %a "$config") == 600 ]]
token=$(sed -n 's/^VISUALIS_SOURCE_TOKEN=//p' "$config")
[[ ${#token} == 64 ]]
! grep -Fq "$token" "$tmp/output"
spool=$(sed -n 's/^VISUALIS_SPOOL=//p' "$config")
[[ $("$cli" spool) == "$spool" ]]
touch "$spool/retained"
printf "old skill" > "$HOME/.agents/skills/visualis/SKILL.md"
if "$cli" doctor >/dev/null; then exit 1; fi
cp "$config" "$tmp/original"
bash "$installer" --no-linger </dev/null >/dev/null
cmp "$config" "$tmp/original"
"$cli" doctor
[[ -f $spool/retained ]]
[[ $(wc -l < "$MOCK_RESTART_LOG") == 2 ]]
if bash "$installer" --bind 127.0.0.2:8790 --no-linger </dev/null; then exit 1; fi
cmp "$config" "$tmp/original"
# First-install interactive menu, exercised in an isolated pseudo-terminal.
mkdir -p "$tmp/menu-home"
printf '3\n' | script -q -e -c "HOME='$tmp/menu-home' bash '$installer' --no-linger" /dev/null > "$tmp/menu-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=192.168.100.100:8790' "$tmp/menu-home/.config/visualis/source.env"
for item in '192.168.1.100:8790 (ens18)' '192.168.100.100:8790 (ens19)' '192.168.3.53:8790 (ens20)' '127.0.0.1:8790 (localhost)' '0.0.0.0:8790 (all IPv4 interfaces)'; do
    grep -Fq "$item" "$tmp/menu-output"
done
if grep -Eq 'wlan0|docker0|172\.17\.0\.1|fe80:' "$tmp/menu-output"; then exit 1; fi
mkdir -p "$tmp/localhost-home" "$tmp/custom-home"
printf '5\n' | script -q -e -c "HOME='$tmp/localhost-home' bash '$installer' --no-linger" /dev/null > "$tmp/localhost-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=127.0.0.1:8790' "$tmp/localhost-home/.config/visualis/source.env"
printf '6\n192.168.3.53:8888\n' | script -q -e -c "HOME='$tmp/custom-home' bash '$installer' --no-linger" /dev/null > "$tmp/custom-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=192.168.3.53:8888' "$tmp/custom-home/.config/visualis/source.env"
mkdir -p "$tmp/all-home" "$tmp/ipv6-home" "$tmp/all-explicit-home"
printf '1\n' | script -q -e -c "HOME='$tmp/all-home' bash '$installer' --no-linger" /dev/null > "$tmp/all-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=0.0.0.0:8790' "$tmp/all-home/.config/visualis/source.env"
grep -Fq '1) 0.0.0.0:8790 (all IPv4 interfaces)' "$tmp/all-output"
printf '\n' | script -q -e -c "HOME='$tmp/default-home' bash '$installer' --no-linger" /dev/null > "$tmp/default-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=0.0.0.0:8790' "$tmp/default-home/.config/visualis/source.env"
HOME="$tmp/noninteractive-home" bash "$installer" --no-linger </dev/null > "$tmp/noninteractive-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=0.0.0.0:8790' "$tmp/noninteractive-home/.config/visualis/source.env"
HOME="$tmp/all-explicit-home" bash "$installer" --bind 0.0.0.0:8790 --no-linger > "$tmp/all-explicit-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=0.0.0.0:8790' "$tmp/all-explicit-home/.config/visualis/source.env"
HOME="$tmp/ipv6-home" bash "$installer" --bind '[::]:8790' --no-linger > "$tmp/ipv6-output"
grep -Fxq 'VISUALIS_SOURCE_BIND=[::]:8790' "$tmp/ipv6-home/.config/visualis/source.env"
# Exercise legacy detection in doctor and safe migration in visualis migrate.
legacy_home="$tmp/legacy-home"
legacy_session="$tmp/legacy-session"
legacy_token="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
mkdir -p "$legacy_home/.config/machina-visualis" "$legacy_home/.local/share/machina-visualis/spool" \
    "$legacy_home/.local/state/agent-angel/runs/run-1" "$legacy_session/.a2" "$legacy_home/.local/bin"
printf 'MV_SPOOL=%s/.local/share/machina-visualis/spool\nMV_SOURCE_BIND=127.0.0.1:8790\nMV_SOURCE_TOKEN=%s\n' \
    "$legacy_home" "$legacy_token" > "$legacy_home/.config/machina-visualis/source.env"
chmod 600 "$legacy_home/.config/machina-visualis/source.env"
touch "$legacy_home/.local/share/machina-visualis/spool/sample.json"
printf '{}' > "$legacy_home/.local/state/agent-angel/runs/run-1/mv-outage.json"
printf 'run-1 exp-1\n' > "$legacy_session/.a2/mv-experiment"
cp "$repo/scripts/visualis" "$legacy_home/.local/bin/visualis"
chmod 755 "$legacy_home/.local/bin/visualis"
# doctor reports legacy items without hiding the health check output
legacy_doctor=$(HOME="$legacy_home" "$legacy_home/.local/bin/visualis" doctor || true)
grep -Fq 'INFO  Config' <<< "$legacy_doctor"
grep -Fq 'INFO  Data' <<< "$legacy_doctor"
grep -Fq 'MV_SPOOL -> VISUALIS_SPOOL' <<< "$legacy_doctor"
grep -Fq 'mv-outage.json -> ' <<< "$legacy_doctor"
! grep -Fq "$legacy_token" <<< "$legacy_doctor"
# --dry-run does not modify disk
dry_out=$(HOME="$legacy_home" "$legacy_home/.local/bin/visualis" migrate --dry-run "$legacy_session")
grep -Fq 'PLAN config directory' <<< "$dry_out"
grep -Fq 'PLAN data directory' <<< "$dry_out"
grep -Fq 'PLAN config key' <<< "$dry_out"
grep -Fq 'PLAN outage marker' <<< "$dry_out"
grep -Fq 'PLAN experiment registration' <<< "$dry_out"
! grep -Fq "$legacy_token" <<< "$dry_out"
[[ -d $legacy_home/.config/machina-visualis ]]
[[ -f $legacy_session/.a2/mv-experiment ]]
# actual migrate renames paths and keys, keeping permissions and token intact
mig_out=$(HOME="$legacy_home" "$legacy_home/.local/bin/visualis" migrate "$legacy_session")
! grep -Fq "$legacy_token" <<< "$mig_out"
[[ ! -e $legacy_home/.config/machina-visualis ]]
[[ -f $legacy_home/.config/visualis/source.env ]]
[[ $(stat -c %a "$legacy_home/.config/visualis/source.env") == 600 ]]
grep -Fxq "VISUALIS_SPOOL=$legacy_home/.local/share/visualis/spool" "$legacy_home/.config/visualis/source.env"
grep -Fxq 'VISUALIS_SOURCE_BIND=127.0.0.1:8790' "$legacy_home/.config/visualis/source.env"
grep -Fxq "VISUALIS_SOURCE_TOKEN=$legacy_token" "$legacy_home/.config/visualis/source.env"
[[ -f $legacy_home/.local/share/visualis/spool/sample.json ]]
[[ -f $legacy_home/.local/state/agent-angel/runs/run-1/visualis-outage.json ]]
[[ -f $legacy_session/.a2/visualis-experiment ]]
# second run is idempotent
idem_out=$(HOME="$legacy_home" "$legacy_home/.local/bin/visualis" migrate "$legacy_session")
grep -Fxq 'Summary: migrated=0 planned=0 skipped=0' <<< "$idem_out"
# conflict is skipped without clobbering
mkdir -p "$legacy_home/.config/machina-visualis"
conflict_out=$(HOME="$legacy_home" "$legacy_home/.local/bin/visualis" migrate)
grep -Fq 'SKIP config directory' <<< "$conflict_out"
[[ -d $legacy_home/.config/machina-visualis ]]
# legacy binaries are skipped until replacement exists and source is healthy, then removed
rmdir "$legacy_home/.config/machina-visualis"
printf '#!/bin/sh\nexit 0\n' > "$legacy_home/.local/bin/mv-source"
printf '#!/bin/sh\nexit 0\n' > "$legacy_home/.local/bin/mv-protocol"
printf '#!/bin/sh\nexit 0\n' > "$legacy_home/.local/bin/visualis-source"
printf '#!/bin/sh\nexit 0\n' > "$legacy_home/.local/bin/visualis-protocol"
chmod 755 "$legacy_home/.local/bin/mv-"* "$legacy_home/.local/bin/visualis-"*
bin_mock="$tmp/bin-mock"
mkdir -p "$bin_mock"
cat > "$bin_mock/systemctl" <<'EOF'
#!/usr/bin/env bash
if [[ $* == '--user is-active --quiet visualis-source.service' ]]; then exit 0; fi
exit 3
EOF
cat > "$bin_mock/curl" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
chmod 755 "$bin_mock/"*
bin_skip=$(HOME="$legacy_home" PATH="$tmp/mock:$PATH" "$legacy_home/.local/bin/visualis" migrate)
grep -Fq 'SKIP executable' <<< "$bin_skip"
[[ -e $legacy_home/.local/bin/mv-source ]]
bin_plan=$(HOME="$legacy_home" PATH="$bin_mock:$PATH" "$legacy_home/.local/bin/visualis" migrate --dry-run)
grep -Fq 'PLAN remove legacy executable' <<< "$bin_plan"
[[ -e $legacy_home/.local/bin/mv-source ]]
bin_done=$(HOME="$legacy_home" PATH="$bin_mock:$PATH" "$legacy_home/.local/bin/visualis" migrate)
grep -Fq 'DONE remove legacy executable' <<< "$bin_done"
[[ ! -e $legacy_home/.local/bin/mv-source && ! -e $legacy_home/.local/bin/mv-protocol ]]
bin_clean=$(HOME="$legacy_home" PATH="$bin_mock:$PATH" "$legacy_home/.local/bin/visualis" migrate)
grep -Fxq 'Summary: migrated=0 planned=0 skipped=0' <<< "$bin_clean"
# Verify bundled SKILL.md version embeds the matching body SHA-256 prefix.
bundled_skill="$repo/skills/visualis/SKILL.md"
declared_ver=$(awk 'BEGIN{fm=0} fm<2 && $0=="---"{fm++; next} fm==1 && $0~/^version:[[:space:]]*/{sub(/^version:[[:space:]]*/,""); sub(/^["'\'']/,""); sub(/["'\'']$/,""); print; exit}' "$bundled_skill")
actual_hash=$(awk 'BEGIN{fm=0} fm<2 && $0=="---"{fm++; next} fm>=2{print}' "$bundled_skill" | sha256sum | cut -c1-8)
[[ $declared_ver =~ \(([0-9a-f]{8})\)$ ]] || { printf 'Missing or invalid version hash in %s: %s\n' "$bundled_skill" "$declared_ver" >&2; exit 1; }
[[ ${BASH_REMATCH[1]} == "$actual_hash" ]] || { printf 'SKILL.md body hash mismatch: declared=%s actual=%s\n' "${BASH_REMATCH[1]}" "$actual_hash" >&2; exit 1; }
printf 'Installer control-flow tests passed.\n'
