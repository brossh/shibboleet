# Runs as root. Saves the settings that decide who can reach this server and starts
# the watcher, which puts them back by itself unless the person says otherwise.
umask 077
R='@ROOT@'
PATH=$R/usr/sbin:$R/sbin:$PATH:/usr/local/sbin; LC_ALL=C; export PATH LC_ALL
have() { command -v "$1" >/dev/null 2>&1; }
[ -n "$R" ] || [ "$(uname -s)" = Linux ] || { echo "error:a way back works only on Linux servers"; exit 1; }
for b in "$R/run" "$R/var/run" "$R/root"; do [ -d "$b" ] && [ -w "$b" ] && break; done
for o in "$b"/brossh-way-back-*; do
  [ "$(cat "$o/state" 2>/dev/null)" = open ] && [ -n "$(find "$o/left" -mmin -1 2>/dev/null)" ] && { echo "error:somebody else is changing this server right now and has a way back open"; exit 1; }
done
D="$b/brossh-way-back-@ID@"
mkdir "$D" 2>/dev/null || { echo "error:Shibboleet cannot write below $b"; exit 1; }
give_up() { rm -rf "$D"; echo "error:$1"; exit 1; }
mkdir "$D/files" "$D/say" || give_up "the settings could not be saved"
chown "${SUDO_UID:-0}" "$D/say" 2>/dev/null
chmod 711 "$D"
cat >"$D/list" <<'END'
/etc/ssh/sshd_config
/etc/ssh/sshd_config.d
/etc/ufw
/etc/default/ufw
/etc/firewalld
/etc/nftables.conf
/etc/nftables
/etc/sysconfig/nftables.conf
/etc/iptables
/etc/iptables.rules
/etc/sysconfig/iptables
/etc/sysconfig/ip6tables
/etc/netplan
/etc/network
/etc/NetworkManager/NetworkManager.conf
/etc/NetworkManager/conf.d
/etc/NetworkManager/system-connections
/etc/systemd/network
/etc/sysconfig/network
/etc/sysconfig/network-scripts
/etc/hosts.allow
/etc/hosts.deny
END
while read -r p; do
  [ -e "$R$p" ] || continue
  { mkdir -p "$D/files$(dirname "$p")" && cp -a "$R$p" "$D/files$p"; } 2>/dev/null || give_up "$p could not be saved"
done <"$D/list"

nft_based=
if have iptables-save; then
  iptables-save >"$D/fw4" 2>/dev/null || rm -f "$D/fw4"
  case "$(iptables -V 2>/dev/null)" in *nf_tables*) nft_based=1;; esac
fi
if have ip6tables-save; then ip6tables-save >"$D/fw6" 2>/dev/null || rm -f "$D/fw6"; fi
if grep -qs incompatible "$D/fw4" "$D/fw6"; then rm -f "$D/fw4" "$D/fw6"; nft_based=; fi
[ -e "$D/fw4" ] || nft_based=
if have firewall-cmd; then
  firewall-cmd --query-panic >/dev/null 2>&1 || : >"$D/calm"
  firewall-cmd --list-all-zones >"$D/zones" 2>/dev/null || rm -f "$D/zones" "$D/calm"
fi
if have nft && nft list tables >"$D/tables" 2>/dev/null; then
  n=0
  while read -r _ family name; do
    n=$((n + 1))
    # The tables of iptables are saved above, in the form that brings all of them back.
    if [ -n "$nft_based" ]; then case "$family $name" in "ip filter"|"ip nat"|"ip mangle"|"ip raw"|"ip security"|"ip6 filter"|"ip6 nat"|"ip6 mangle"|"ip6 raw"|"ip6 security") continue;; esac; fi
    { echo "table $family $name {}"; echo "delete table $family $name"; nft list table "$family" "$name"; } >"$D/table$n" 2>/dev/null
    nft -c -f "$D/table$n" >/dev/null 2>&1 || { rm -f "$D/table$n"; [ -e "$D/zones" ] && [ "$name" = firewalld ] || echo "note:table:$family $name"; }
  done <"$D/tables"
else rm -f "$D/tables"; fi
if have ip; then
  ip -o link show up 2>/dev/null | awk -F': ' '{sub(/@.*/, "", $2); print $2}' >"$D/links"
  ip -o addr show 2>/dev/null | awk '($3 == "inet" || $3 == "inet6") && !/scope (link|host)/ {print $2, $4 (match($0, / brd [^ ]+/) ? substr($0, RSTART, RLENGTH) : "") (match($0, / metric [0-9]+/) ? substr($0, RSTART, RLENGTH) : "")}' >"$D/addresses"
  for v in 4 6; do ip -$v -o route show 2>/dev/null >"$D/routes$v" || rm -f "$D/routes$v"; done
fi
if have nmcli; then nmcli -t -f UUID connection show --active >"$D/connections" 2>/dev/null || rm -f "$D/connections"; fi
if [ -d "$R/run/systemd/system" ] && have systemctl; then
  for s in ssh.service sshd.service ssh.socket sshd.socket ufw.service firewalld.service nftables.service iptables.service ip6tables.service netfilter-persistent.service NetworkManager.service systemd-networkd.service networking.service; do
    # One service can have two names: sshd.service is ssh.service on Debian.
    id=$(systemctl show -p Id --value "$s" 2>/dev/null)
    [ -z "$id" ] || [ "$id" = "$s" ] || continue
    e=$(systemctl is-enabled "$s" 2>/dev/null | head -n 1)
    [ -n "$e" ] && [ "$e" != not-found ] && echo "$s $(systemctl is-active "$s" 2>/dev/null | head -n 1) $e"
  done >"$D/services"
elif have rc-service; then
  for s in sshd dropbear ufw firewalld nftables iptables ip6tables networking; do
    [ -e "$R/etc/init.d/$s" ] || continue
    was=inactive; rc-service "$s" status >/dev/null 2>&1 && was=active
    level=$(rc-update show 2>/dev/null | awk -v s="$s" '$1 == s {print $3; exit}')
    echo "$s $was ${level:--}"
  done >"$D/rc"
fi

# What the person should know before going on.
if have sshd; then
  wrong=$(sshd -t 2>&1 | grep -v 'privilege separation' | head -n 1)
  [ -n "$wrong" ] && echo "note:sshd:$wrong"
fi
main=
for s in ssh sshd; do
  case "$main" in ''|0) main=$(systemctl show -p MainPID --value "$s" 2>/dev/null);; esac
done
case "$main" in ''|0) main=$(cat "$R/run/sshd.pid" 2>/dev/null);; esac
age=$(ps -o etimes= -p "${main:-0}" 2>/dev/null | tr -d ' ')
if [ -n "$age" ]; then
  for f in "$R/etc/ssh/sshd_config" "$R"/etc/ssh/sshd_config.d/*; do
    [ -f "$f" ] && t=$(stat -c %Y "$f" 2>/dev/null) && [ $(($(date +%s) - t)) -lt "$age" ] && { echo "note:edited:${f#"$R"}"; break; }
  done
fi

cat >"$D/watch" <<'END_OF_WATCH'
@WATCH@
END_OF_WATCH
if [ -d "$R/run/systemd/system" ] && have systemd-run && {
  systemd-run --quiet --collect --unit="brossh-way-back-@ID@" /bin/sh "$D/watch" "$D" "$R" @SECONDS@ </dev/null >/dev/null 2>&1 ||
  systemd-run --quiet --unit="brossh-way-back-@ID@" /bin/sh "$D/watch" "$D" "$R" @SECONDS@ </dev/null >/dev/null 2>&1; }; then :
elif have setsid; then setsid nohup /bin/sh "$D/watch" "$D" "$R" @SECONDS@ </dev/null >/dev/null 2>&1 &
else nohup /bin/sh "$D/watch" "$D" "$R" @SECONDS@ </dev/null >/dev/null 2>&1 &
fi
i=0
until [ -e "$D/left" ]; do
  i=$((i + 1)); [ $i -gt 8 ] && give_up "the server did not start the program that puts the settings back"
  sleep 1
done
echo "folder:$D"
