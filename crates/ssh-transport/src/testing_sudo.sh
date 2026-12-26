#!/bin/bash
# Stands in for sudo in tests: the options below work like the real ones, and root needs
# no password. With -k and a command or -v no ticket is used and none is written.
ticket="${0%/*}/sudo-ticket"
prompt='[sudo] password: ' stdin='' never='' only='' forget=''
while [ $# -gt 0 ]; do
  case $1 in
    -k) forget=1;; -v) only=1;; -n) never=1;; -S) stdin=1;; -E | -H) ;; -u) export SUDO_FOR=$2; shift;;
    -p) prompt=${2//%%/%}; shift;; --) shift; break;; [A-Za-z_]*=*) export "$1";; *) break;;
  esac
  shift
done
[ -n "$forget" ] && [ $# = 0 ] && [ -z "$only" ] && { rm -f "$ticket"; exit 0; }
if [ "$ROOT" != yes ] && { [ -n "$forget" ] || [ ! -e "$ticket" ]; }; then
  [ -n "$never" ] && { echo 'sudo: a password is required' >&2; exit 1; }
  tries=0
  while :; do
    if [ -n "$stdin" ]; then printf '%s' "$prompt" >&2; IFS= read -r answer || exit 1
    else stty -echo </dev/tty; printf '%s' "$prompt" >/dev/tty; IFS= read -r answer </dev/tty || exit 1; echo >/dev/tty; fi
    [ "$answer" = 'secret-not-in-logs' ] && break
    echo 'Sorry, try again.' >&2
    echo wrong >>"${0%/*}/sudo-tries"
    tries=$((tries + 1)); [ $tries = 3 ] && { echo 'sudo: 3 incorrect password attempts' >&2; exit 1; }
  done
  [ -n "$stdin$forget" ] || : >"$ticket"
fi
[ -n "$only" ] && exit 0
ROOT=yes exec "$@"
