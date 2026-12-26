# Runs as root on the server, on its own: no connection is needed to put the settings back.
D=$1 R=$2 left=$3
umask 022
PATH=$R/usr/sbin:$R/sbin:$PATH:/usr/local/sbin; LC_ALL=C; export PATH LC_ALL
trap '' HUP
have() { command -v "$1" >/dev/null 2>&1; }
state() { echo "$1" >"$D/state.new"; mv -f "$D/state.new" "$D/state"; }
finish() { state "$1"; rm -rf "$D/files"; sleep @STAY@; rm -rf "$D"; exit 0; }
say() { echo "$1" >>"$D/result"; }
state open
while [ "$left" -gt 0 ]; do
  echo "$left" >"$D/left.new"; mv -f "$D/left.new" "$D/left"
  [ -e "$D/say/keep" ] && finish kept
  [ -e "$D/say/undo" ] && break
  if [ -e "$D/say/more" ]; then rm -f "$D/say/more"; left=$((left + 300)); fi
  sleep 1
  left=$((left - 1))
done
[ -e "$D/say/keep" ] && finish kept
state undoing

# Stopped before the files are put back: some of these save their rules when they stop.
rc_level() { rc-update show 2>/dev/null | awk -v s="$1" '$1 == s {print $3; exit}'; }
if [ -e "$D/rc" ]; then
  while read -r s was level; do
    now=$(rc_level "$s")
    if [ "${now:--}" != "$level" ]; then
      [ -n "$now" ] && rc-update del "$s" "$now"
      [ "$level" != - ] && rc-update add "$s" "$level"
    fi
    case "$was:$s" in *:sshd|*:dropbear) ;; inactive:*) rc-service "$s" status >/dev/null 2>&1 && rc-service "$s" stop && say "stopped:$s";; esac
  done <"$D/rc"
fi

ssh= net= plan=
A="$R/root/brossh-undone-$(date +%Y%m%d-%H%M%S)"
while read -r p; do
  old="$D/files$p" now="$R$p"
  [ -e "$old" ] || [ -e "$now" ] || continue
  diff -r "$old" "$now" >/dev/null 2>&1 && continue
  if [ -e "$old" ] && ! cp -a "$old" "$now.brossh-new"; then rm -rf "$now.brossh-new"; say "failed:$p"; continue; fi
  # What the person wrote is not lost, only out of use.
  if [ -e "$now" ] && ! { (umask 077; mkdir -p "$A$(dirname "$p")") && mv "$now" "$A$p"; }; then rm -rf "$now.brossh-new"; say "failed:$p"; continue; fi
  if [ -e "$old" ] && ! mv "$now.brossh-new" "$now"; then mv "$A$p" "$now"; say "failed:$p"; continue; fi
  say "file:$p"
  case "$p" in
    /etc/ssh/*) ssh=1;;
    /etc/netplan) net=1; plan=1;;
    /etc/network*|/etc/NetworkManager*|/etc/systemd/network|/etc/sysconfig/network*) net=1;;
  esac
done <"$D/list"

if [ -e "$D/services" ]; then
  systemctl daemon-reload
  while read -r s was enabled; do
    now=$(systemctl is-enabled "$s" 2>/dev/null | head -n 1)
    if [ "$now" != "$enabled" ]; then
      case "$now" in masked*) systemctl unmask "$s";; esac
      case "$enabled" in enabled) systemctl enable "$s";; disabled) systemctl disable "$s";; esac
    fi
    now=$(systemctl is-active "$s" 2>/dev/null | head -n 1)
    case "$was:$now:$s" in
      active:active:*) ;;
      active:*) systemctl start "$s"; say "started:$s";;
      *:active:ssh*) ;;
      *:active:*) systemctl stop "$s"; say "stopped:$s";;
    esac
  done <"$D/services"
fi

if [ -e "$D/rc" ]; then
  while read -r s was _; do
    [ "$was" = active ] || continue
    rc-service "$s" status >/dev/null 2>&1 && continue
    rc-service "$s" start
    # One that crashed counts as started until it is told otherwise.
    rc-service "$s" status >/dev/null 2>&1 || { rc-service "$s" zap; rc-service "$s" start; }
    say "started:$s"
  done <"$D/rc"
fi

if [ -e "$D/calm" ] && firewall-cmd --query-panic >/dev/null 2>&1; then
  firewall-cmd --panic-off && say "rules:firewalld"
fi
if [ -e "$D/zones" ] && ! firewall-cmd --list-all-zones 2>/dev/null | diff - "$D/zones" >/dev/null 2>&1; then
  firewall-cmd --reload && say "rules:firewalld"
fi
rules() { sed -e '/^#/d' -e 's/\[[0-9]*:[0-9]*\]//g' -e 's/packets [0-9]* bytes [0-9]*//g'; }
bring_back() { # program, saved rules
  [ -e "$2" ] || return
  # Compared first: a server without any rules has no tables to list.
  [ "$("$1-save" 2>/dev/null | rules)" = "$(rules <"$2")" ] && return
  grep -q '^\*filter' "$2" || printf '*filter\n:INPUT ACCEPT [0:0]\n:FORWARD ACCEPT [0:0]\n:OUTPUT ACCEPT [0:0]\nCOMMIT\n' >>"$2"
  [ "$("$1-save" 2>/dev/null | rules)" = "$(rules <"$2")" ] && return
  if "$1-restore" -w 10 <"$2" || "$1-restore" <"$2"; then say "rules:$1"; else say "failed:$1"; fi
}
bring_back iptables "$D/fw4"
bring_back ip6tables "$D/fw6"
if [ -e "$D/tables" ]; then
  nft list tables 2>/dev/null >"$D/tables.now"
  while read -r table; do
    grep -Fxq "$table" "$D/tables" || { nft delete $table && say "rules:nftables"; }
  done <"$D/tables.now"
  n=0
  while read -r _ family name; do
    n=$((n + 1))
    [ -e "$D/table$n" ] || continue
    [ "$(nft list table "$family" "$name" 2>/dev/null | rules)" = "$(sed 1,2d "$D/table$n" | rules)" ] && continue
    if nft -f "$D/table$n"; then say "rules:nftables"; else say "failed:nftables $family $name"; fi
  done <"$D/tables"
fi

if have ip; then
  [ -n "$plan" ] && have netplan && netplan apply
  [ -n "$net" ] && have networkctl && networkctl reload
  if [ -e "$D/connections" ]; then
    [ -n "$net" ] && nmcli connection reload
    while read -r id; do
      nmcli -t -f UUID connection show --active | grep -Fxq "$id" || { nmcli connection up "$id" && say "network:a connection of NetworkManager"; }
    done <"$D/connections"
  fi
  while read -r link; do
    [ -n "$(ip -o link show up dev "$link" 2>/dev/null)" ] || { ip link set "$link" up && say "network:$link"; }
  done <"$D/links"
  while read -r link address more; do
    # The words of `more` are separate arguments; old programs do not know all of them.
    ip -o addr show dev "$link" 2>/dev/null | grep -Fq " $address " || { { ip addr add "$address" $more dev "$link" || ip addr add "$address" dev "$link"; } && say "network:$address"; }
  done <"$D/addresses"
  plain() { sed -e 's/ linkdown//g' -e 's/ dead//g' -e 's/ expires [0-9]*sec//g' -e 's/\\//g' -e 's/ *$//' | grep -v 'proto kernel'; }
  for v in 4 6; do
    [ -e "$D/routes$v" ] || continue
    plain <"$D/routes$v" >"$D/routes.was"
    ip -$v -o route show 2>/dev/null | plain >"$D/routes.now"
    # The words of a route are separate arguments.
    while read -r route; do grep -Fxq -- "$route" "$D/routes.was" || { ip -$v route del $route && say "network:route ${route%% *}"; }; done <"$D/routes.now"
    while read -r route; do grep -Fxq -- "$route" "$D/routes.now" || { ip -$v route replace $route && say "network:route ${route%% *}"; }; done <"$D/routes.was"
  done
fi

if [ -n "$ssh" ]; then
  if [ -e "$D/services" ]; then
    grep -q '^ssh.*active' "$D/services" && while read -r s was _; do
      grep -Fxq "started:$s" "$D/result" 2>/dev/null && continue
      case "$s:$was" in ssh*:active) systemctl restart "$s" && say "restarted:$s";; esac
    done <"$D/services"
  elif have rc-service; then
    s=sshd; [ -e "$R/etc/init.d/sshd" ] || s=dropbear
    grep -Fxq "started:$s" "$D/result" 2>/dev/null || { rc-service "$s" restart && say "restarted:$s"; }
  else { service ssh restart || service sshd restart || kill -HUP "$(cat "$R/run/sshd.pid")"; } && say "restarted:ssh"
  fi
fi
[ -d "$A" ] && say "saved:${A#"$R"}"
finish undone
