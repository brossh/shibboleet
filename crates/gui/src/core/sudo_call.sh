# Shibboleet: the sudo of one command of an agent. It has no rights of its own: it tells the helper
# of Shibboleet that it was called, and passes on what the helper prints. See sudo_helper.sh.
b_dir=${0%/*} b_naps=0
# Only the whole program says 42, and not one that was cut off by a full disk.
[ "${1-}" != --brossh-try ] || exit 42
# Another user of the same terminal has nothing to do with the password of this one.
b_same() { [ -z "$b_user" ] || [ "$(id -u)" = "$b_user" ]; }
b_nap() { if sleep "$1" 2>/dev/null; then b_naps=$((b_naps + 1)); else sleep 1; b_naps=$((b_naps + 20)); fi; }
# Without the helper it is the usual sudo, but one that never waits for a password.
b_usual() { exec "$b_sudo" -n "$@"; }
# Only the helper can read what is written here. Without it this would wait for ever.
b_tell() { echo "$1" >"$b_dir/ask" & b_teller=$!; }

# The call was allowed, and the helper is about to run it.
if [ "${1-}" = --brossh-run ]; then
  b_at=$2 b_in='' b_last=''
  for b_n in 0 1 2; do [ -L "/proc/$$/fd/$b_n" ] || eval "exec $b_n<>/dev/null"; done
  # What the program prints when a signal ends it still has to come through.
  b_pass() { trap '' HUP INT QUIT TERM; exec cat; }
  exec 4<&0
  b_pass <"$b_at/out" 4<&- &
  b_out=$! b_err=$!
  if [ -p "$b_at/err" ]; then b_pass <"$b_at/err" >&2 4<&- & b_err=$!; fi
  if [ -p "$b_at/in" ]; then cat <&4 >"$b_at/in" 4<&- & b_in=$!; fi
  # The helper opens this one when it has those, so none of them can come too late.
  exec 4<&- 5<"$b_at/end"
  # It starts the program when this opens, and ends it when this closes.
  exec 3>"$b_at/hold"
  # A signal goes on to the program, and this ends together with it.
  for b_sig in HUP INT QUIT TERM USR1 USR2; do trap "b_got=1 b_last=$b_sig; echo $b_sig 2>/dev/null >&3" "$b_sig"; done
  # The program can have ended just now.
  trap '' PIPE
  while :; do
    b_got=''
    IFS= read -r b_code <&5 && break
    [ -n "$b_got" ] || { b_code=1; break; }
  done
  exec 3>&- 5<&-
  [ -z "$b_in" ] || { kill "$b_in"; wait "$b_in"; } 2>/dev/null
  # The last output is on its way. A program that was left behind may print for ever.
  b_naps=0 b_most=40
  # But much of it needs long on a slow line, and the rest of the command must not begin before.
  while read -r b_key b_value; do [ "$b_key" != rchar: ] || [ "$b_value" -lt 60000 ] || b_most=200; done 2>/dev/null <"/proc/$b_out/io"
  # Who interrupts a command does not want to wait.
  [ -z "$b_last" ] || b_most=6
  while [ "$b_naps" -lt "$b_most" ] && { kill -0 "$b_out" || kill -0 "$b_err"; } 2>/dev/null; do b_nap 0.05; done
  # The program only wrote into a pipe, so it does not know that a disk is full.
  b_fine() { kill -0 "$1" 2>/dev/null || wait "$1" || [ $? != 1 ]; }
  [ "$b_code" != 0 ] || { b_fine "$b_out" && b_fine "$b_err"; } || b_code=1
  # A shell gives up the rest of its line only if INT has really ended this.
  case $b_last$b_code in INT130 | INT143) trap - INT; kill -s INT "$$";; esac
  exit "$b_code"
fi

# Whether no answer will come any more. A server with much to do needs a while for it. Some servers
# hide the programs of others.
b_seen=''
[ ! -e "/proc/$b_helper" ] || b_seen=1
b_gone() { [ ! -p "$b_dir/ask" ] || { [ -n "$b_seen" ] && [ ! -e "/proc/$b_helper" ]; } || [ "$b_naps" -ge 1200 ]; }

# The shell of the command says that it begins.
if [ "${1-}" = --brossh-line ]; then
  [ -w "$b_dir/ask" ] && b_same || exit 1
  b_tell "shell $PPID"
  until [ -e "$b_dir/heard" ]; do
    ! b_gone || { kill "$b_teller" 2>/dev/null; exit 1; }
    b_nap 0.01
  done
  exit 0
fi

IFS= read -r b_line <"/proc/$$/stat"
b_born() { b_at=$b_dir/$$.${20}; }
set -f
b_born ${b_line##*) }
set +f
[ -w "$b_dir/ask" ] && b_same || b_usual "$@"
b_tell "$$"
until [ -e "$b_at/answer" ]; do
  if b_gone; then
    kill "$b_teller" 2>/dev/null
    b_usual "$@"
  fi
  b_nap 0.05
done
{ IFS= read -r b_do; IFS= read -r b_text; } <"$b_at/answer"
case $b_do in
  # From here on without the words of the call: "sudo pkill -f NAME" would find them in the list of
  # processes and end this one too.
  run) exec "$0" --brossh-run "$b_at";;
  own) exec "$b_sudo" "$b_text" "$@";;
  *) [ -z "$b_text" ] || printf 'Shibboleet: %s\n' "$b_text" >&2; exit "$b_do";;
esac
