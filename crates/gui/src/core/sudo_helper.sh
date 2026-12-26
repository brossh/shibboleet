# Runs as root on a channel of its own while one command of an agent runs. Shibboleet gives orders
# on the input and reads the output; nothing else on the server can reach the two.
#
# The command only gets a folder in front of its PATH, with a program named sudo in it. That
# program says "I was called". What it was called with is read here from the kernel, Shibboleet
# decides, and only then the words that Shibboleet sends run, here, and their output goes back to the
# caller. So neither the password nor a permission is ever within reach of the command. The shell
# of the command signs the calls that it makes itself, see sudo_own.sh.
#
# Between two at signs stands what Shibboleet puts in: the texts of the other files, a key, the
# number of the shell if it is known, and whether the shell may sign.
#
# Names start with b_ so that they meet no variable that the programs below would get to see.
b_sudo=$1 b_mask=$(umask) b_home='' b_dir='' b_shell='@SHELL@' b_listener='' b_waiter='' b_own='' b_hears=''
b_n='
'
umask 022
unset ENV BASH_ENV
exec 3>&1 2>/dev/null
if command -v setsid >/dev/null; then
  b_own=setsid
  # What a shell starts in the background is deaf to INT and QUIT, unless one of these helps.
  for b_try in '' 'env --default-signal=INT,QUIT'; do
    (trap - INT QUIT; exec $b_try grep -q '^SigIgn:.*[0189]$' /proc/self/status) &
    if wait "$!"; then b_own="$b_try setsid" b_hears=1; break; fi
  done
fi

# The kill of dash needs them in front of the number of a group, and that of busybox takes them for one.
b_dashes=--
kill -s 0 -- "$$" || b_dashes=''

b_hex() { od -An -v -tx1 | tr -d ' \n'; }

# What the kernel knows about process $1: its parent, its session, its marks, and when it began.
b_look() {
  IFS= read -r b_line <"/proc/$1/stat" || return 1
  set -f
  set -- ${b_line##*) }
  set +f
  # Z has ended already.
  case $1$2$4$7${20} in Z* | ? | ?*[!0-9]*) return 1;; esac
  b_parent=$2 b_session=$4 b_marks=$7 b_born=${20}
}

# Whether process $1 belongs to the account.
b_ours() {
  [ -n "${SUDO_UID-}" ] || return 0
  while read -r b_key b_uid b_rest; do
    [ "$b_key" != Uid: ] || { [ "$b_uid" = "$SUDO_UID" ]; return; }
  done <"/proc/$1/status"
  return 1
}

# Whether a program of the account has the file $1 open, apart from the processes $2. No other
# account could open it. To look at the files of the others can take for ever: a network drive that
# is gone does not answer.
b_shared() {
  for b_file in /proc/[0-9]*; do
    b_who=${b_file#/proc/}
    case $2 in *" $b_who "*) continue;; esac
    b_ours "$b_who" || continue
    for b_file in "/proc/$b_who/fd"/*; do [ ! "$b_file" -ef "$1" ] || return 0; done
  done
  return 1
}

# Nobody else may have the line to Shibboleet open. This finds a program that got hold of it before
# sudo started, when it still belonged to the account.
b_alone() {
  chown 0:0 "/proc/$$/fd/0" && chmod 600 "/proc/$$/fd/0"
  b_family=" $$ " b_next=$$
  while b_look "$b_next" && [ "$b_parent" -gt 1 ]; do b_next=$b_parent b_family="$b_family$b_next "; done
  ! b_shared "/proc/$$/fd/0" "$b_family"
}

# Whether process $1 has the line open.
b_has() { case $(ls -l "/proc/$1/fd") in *" $b_dir/line"*) return 0;; esac; return 1; }

# Give the shell the text with which it signs its calls. Nobody else may get the key in it. So the
# line is closed for everybody else first, and the text only comes if the shell alone has it open.
b_teach() {
  [ -n '@SIGN@' ] || return
  # fish and csh have other functions, and ksh can call them without a process of its own.
  case $(readlink "/proc/$b_shell/exe") in */fish | */*csh | */*ksh*) return;; esac
  mkfifo -m 600 "$b_dir/new" && exec 8<>"$b_dir/new" || return
  [ -z "${SUDO_UID-}" ] || chown "$SUDO_UID" "$b_dir/new"
  mv "$b_dir/new" "$b_dir/line"
  : >"$b_dir/heard"
  read -r b_me b_rest </proc/self/stat
  b_naps=0 b_others=''
  until b_has "$b_shell"; do
    [ "$b_naps" -lt 300 ] || { rm -f "$b_dir/line"; exec 8>&-; return; }
    b_naps=$((b_naps + 1))
    sleep 0.01 || sleep 1
  done
  [ -z "${SUDO_UID-}" ] || chown 0:0 "$b_dir/line" || b_others=1
  chmod 0 "$b_dir/line"
  rm -f "$b_dir/line"
  if [ -n "$b_others" ] || b_shared "/proc/$b_me/fd/8" " $b_shell $b_me "; then
    # Without a key no call is one of the shell.
    b_signs=1
    echo spied
  else
    sed "s|@DIR@|$b_dir|g; s|@HELPER@|$$|g" >&8 <<'BROSSH_FILE'
@OWN@
BROSSH_FILE
  fi
  exec 8>&-
}

# How process $1 comes from the shell of the command: "yes" if all between the two are copies of
# that shell, which only the shell itself can make. Programs on the way are listed behind it.
# What was there before the command does not belong to it.
b_descend() {
  b_next=$1 b_way=yes b_steps=0
  while [ "$b_next" != "$b_shell" ]; do
    b_steps=$((b_steps + 1))
    if [ "$b_steps" -gt 30 ] || [ "$b_next" -le 1 ] || ! b_look "$b_next"; then b_way=no; return; fi
    # 64 is the mark of a process that has not started a program since it was copied.
    [ $((b_marks & 64)) -ne 0 ] || b_way="$b_way,$(readlink "/proc/$b_next/exe" | b_hex):$(b_hex <"/proc/$b_next/cmdline")"
    b_next=$b_parent
  done
  # Now b_born is when the shell made the first of them.
  [ "$b_born" -ge "$b_began" ] || b_way=no
  if [ -e "$b_home/ended" ] && IFS= read -r b_end <"$b_home/ended" && [ "$b_born" -gt "$b_end" ]; then b_way=no; fi
}

# Tell Shibboleet about every call, and what is true about the caller.
b_listen() {
  b_begun='' b_signs='' b_signed=' ' b_odd=''
  read -r b_kernel </proc/version
  case $b_kernel in *_NT-*) b_odd=' ';; esac
  while IFS= read -r b_said; do
    b_kind=call
    case $b_said in
      'shell '*) b_kind=shell b_said=${b_said#shell };;
      '@KEY@ ready') b_signs=1; continue;;
      '@KEY@ '*) b_kind=sign b_said=${b_said#* };;
    esac
    case $b_said in '' | *[!0-9]*) continue;; esac
    # Git Bash, where the tests run, is no Linux: a process that starts another program in its
    # place is gone for a moment and begins anew, and of two lines the second can come first.
    if [ -n "$b_odd" ]; then
      case $b_kind$b_signed$b_odd in
        sign*) b_signed="$b_signed$b_said. "; continue;;
        shell* | *" $b_said. "*) ;;
        *) [ -z "$b_signs" ] || { b_odd="$b_odd$b_said. "; echo "$b_said" >"$b_dir/ask" & continue; };;
      esac
    fi
    b_look "$b_said" && b_ours "$b_said" || continue
    case $b_kind in
      shell)
        # Shibboleet knows the shell of a terminal. Otherwise it is the first that says so.
        [ -z "$b_begun" ] && [ "$b_said" = "${b_shell:-$b_said}" ] || continue
        b_begun=1 b_shell=$b_said b_own_input=$(readlink "/proc/$b_shell/fd/0")
        echo "$b_shell $b_session" >"$b_home/shell"
        b_teach
        : >"$b_dir/heard"
        continue;;
      sign) b_signed="$b_signed$b_said.$b_born "; continue;;
    esac
    b_since=$b_born b_from=$b_parent b_input=- b_values=- b_sign=-
    if [ -n "$b_signs" ]; then
      b_sign=other b_mark="$b_said.$b_since"
      [ -z "$b_odd" ] || b_mark="$b_said."
      case $b_signed in *" $b_mark "*) b_sign=own b_signed=${b_signed%%" $b_mark "*}' '${b_signed#*" $b_mark "};; esac
    fi
    [ "$b_said" != "$b_shell" ] || b_from=$b_shell
    b_zero=/proc/$b_said/fd/0
    case $(readlink "$b_zero") in
      # What the shell itself had for input was not given to it by the command.
      "$b_own_input") ;;
      /dev/zero | /dev/random | /dev/urandom) b_input=in;;
      # What is typed in the terminal is for no program of root.
      *) if [ -p "$b_zero" ] || [ -f "$b_zero" ] || [ -S "$b_zero" ]; then b_input=in; fi;;
    esac
    b_words=$(b_hex <"/proc/$b_said/cmdline")
    case ${b_words#*2f7375646f} in
      # -E and --preserve-env want the variables of the caller. (Behind "sudo", 00 is the end of a word.)
      *002d*45* | *002d2d70*) b_values=$(b_hex <"/proc/$b_said/environ");;
      # These sudo lets through by itself.
      *) b_values=$(tr '\0' '\n' <"/proc/$b_said/environ" | grep -E '^(LANG|LANGUAGE|LC_[A-Z]+|TZ)=' | tr '\n' '\0' | b_hex);;
    esac
    b_place=$(readlink "/proc/$b_said/cwd" | b_hex)
    b_descend "$b_from"
    echo "call $b_said $b_since $b_way $b_sign $b_input ${b_place:--} ${b_words:--} ${b_values:--}"
  done >&3
}

# Remove folder $1. What says whose it is goes last: if this is interrupted, the next one goes on.
b_remove() {
  b_old=$1
  set --
  for b_part in "$b_old"/*; do [ "${b_part##*/}" = by ] || set -- "$@" "$b_part"; done
  rm -rf "$@" "$b_old"
}

# A helper that was killed could not remove its folder.
b_sweep() {
  for b_old in "$1"/.brossh-*; do
    [ ! -L "$b_old" ] && [ -O "$b_old" ] && read -r b_who b_since <"$b_old/by" || continue
    b_look "$b_who" && [ "$b_born" = "$b_since" ] || b_remove "$b_old"
  done
}

# The folder for the command. Only who is told the name of the inner one gets into it, and where
# only root can write nobody else can put something in its place later.
b_open() {
  b_look "$$" && b_me="$$ $b_born"
  for b_try in /run /var/lib /var/tmp /tmp; do
    b_sweep "$b_try"
    b_home=$(mktemp -d "$b_try/.brossh-XXXXXXXXXX") && echo "$b_me" >"$b_home/by" || continue
    if chmod 711 "$b_home" && b_dir=$(mktemp -d "$b_home/XXXXXXXXXXXXXXXX") && chmod 755 "$b_dir" && mkfifo -m 622 "$b_dir/ask"; then
      # The account can only write there: nobody can read what others say.
      [ -z "${SUDO_GID-}" ] || { chown "0:$SUDO_GID" "$b_dir/ask" && chmod 620 "$b_dir/ask"; }
      { echo '#!/bin/sh'; echo "b_sudo='$b_sudo' b_helper=$$ b_user=${SUDO_UID-}"; cat <<'BROSSH_FILE'
@CALL@
BROSSH_FILE
      } >"$b_dir/sudo"
      chmod 755 "$b_dir/sudo"
      # Programs cannot be started from every folder, and a full disk leaves only the start of a file.
      "$b_dir/sudo" --brossh-try
      if [ $? = 42 ]; then
        # Only the one who listens reads there, and it hears the end as soon as this program, which
        # is the last who can write, is gone, whatever ended it. To open it both ways waits for nobody.
        exec 5<>"$b_dir/ask"
        # (With exec, because dash keeps a copy of what it closes for a function.)
        (exec <"$b_dir/ask" 5>&-; b_listen) &
        b_listener=$!
        exec 4>"$b_dir/ask" 5>&-
        return
      fi
    fi
    rm -rf "$b_home"
  done
  return 1
}

# Whether process $1 can still call sudo: it has not been answered, and does not only pass on
# what the answer prints.
b_open_end() {
  b_look "$1" || return 1
  for b_at in "$b_dir/$1".* "$b_dir/$b_parent".*; do [ ! -d "$b_at" ] || return 1; done
}

# Whether a program of the command still runs that can call sudo later.
b_left() {
  read -r b_shell b_same <"$b_home/shell" || return 1
  for b_file in /proc/[0-9]*/stat; do
    b_who=${b_file#/proc/} b_who=${b_who%/*}
    [ "$b_who" != "$b_shell" ] && b_look "$b_who" && [ "$b_session" = "$b_same" ] || continue
    [ "$b_born" -ge "$b_began" ] && [ "$b_born" -le "$b_end" ] && b_open_end "$b_who" && return 0
  done
  # With a session of its own it still has the folder in its PATH.
  for b_file in $(grep -lsF "$b_dir" /proc/[0-9]*/environ); do
    b_who=${b_file#/proc/}
    b_open_end "${b_who%/*}" && return 0
  done
  return 1
}

# The command has ended, so nothing here is stopped any more. Say when nobody is left who can call.
b_ended() {
  b_end=$(b_look self && echo "$b_born")
  echo "$b_end" >"$b_home/new" && mv "$b_home/new" "$b_home/ended"
  trap 'b_close' EXIT
  echo ended
  {
    b_pause=1
    while b_left; do sleep "$b_pause"; [ "$b_pause" -gt 8 ] || b_pause=$((b_pause * 2)); done
    echo idle
  } 4>&- &
  b_waiter=$!
}

# What b_find needs for a program that goes on, in a folder that goes away together with it.
b_save() {
  IFS= read -r b_who <"$b_at/on" && b_look "$b_who" && b_old=$(mktemp -d "${b_home%/*}/.brossh-XXXXXXXXXX") || return
  echo "$b_who $b_born" >"$b_old/by"
  b_old=$b_old/job/${b_at##*/}
  mkdir -p "$b_old" && mv "$b_at/job" "$b_old/job"
}

# Remove the folder. What still runs goes on, unless $1 is "stop".
b_close() {
  exec 4>&-
  for b_at in "$b_dir"/*.*; do
    # Without "on" it still waits for a caller, and none will come.
    if [ ! -e "$b_at/on" ]; then b_file=by; elif [ "$1" = stop ]; then b_file=on; else b_save; continue; fi
    IFS= read -r b_who <"$b_at/$b_file" && kill "$b_who"
  done
  b_remove "$b_home"
  # A program of the account can still have the line open. (The second number may be missing.)
  kill "$b_listener" $b_waiter
}

b_answer() { printf '%s\n%s\n' "$1" "$2" >"$b_at/new" && mv "$b_at/new" "$b_at/answer"; }

# say PID SINCE CODE TEXT
b_say() {
  b_at=$b_dir/$1.$2
  mkdir -m 755 "$b_at" && b_answer "$3" "$4"
}

# Send signal $1 to the program and what it started.
b_pass() {
  # Without a group of its own only the first of its processes would hear these.
  case $1 in INT | QUIT | 2 | 3) [ -n "$b_hears" ] || set -- TERM;; esac
  kill -s "$1" $b_dashes "-$b_job" || kill -s "$1" "$b_job"
}

# Find the program for which process $1 waits: a caller, or the copy of the shell that & made for one.
# It can also belong to an earlier command. The copy of the shell ends together with its terminal, but
# the caller does not if the program goes on: sudo nohup ./server & echo $! >pid
b_find() {
  case $1 in '' | *[!0-9]*) return 1;; esac
  b_born=''
  b_look "$1" || [ ! -e "/proc/$1" ] || return
  b_this=$b_born
  for b_old in "${b_home%/*}"/.brossh-*; do
    [ ! -L "$b_old" ] && [ -O "$b_old" ] || continue
    for b_file in "$b_old"/*/*.*/job; do
      read -r b_job b_names <"$b_file" || continue
      case " $b_names " in *" $1.$b_this "*) return 0;; esac
      [ -z "$b_this" ] || continue
      case $b_names in *" $1."*) b_look "${b_names%%.*}" && [ "${b_names%%.*}.$b_born" = "${b_names%% *}" ] && return 0;; esac
    done
  done
  return 1
}

# What nohup does if the output of the caller, or the one for errors, is a terminal. Here nohup only
# sees pipes, and those end together with the terminal.
b_shown() { case $(readlink "/proc/$b_who/fd/$1") in /dev/pt[sy]* | /dev/tty* | /dev/console) return 0;; esac; return 1; }
b_keep() {
  if b_shown 1; then
    for b_file in nohup.out "$HOME/nohup.out"; do
      (umask 077; true >>"$b_file") 2>/dev/null || continue
      echo "nohup: ignoring input and appending output to '$b_file'" >&2
      exec >>"$b_file"
      ! b_shown 2 || exec 2>&1
      return
    done
  elif b_shown 2; then
    echo "nohup: redirecting stderr to stdout" >&2
    exec 2>&1
  fi
}

# Until the program runs nobody else hears that the caller has ended, and who reads what it prints
# would wait for good: timeout 2 sudo x | tee log
b_guard() {
  while sleep 1; [ -e "$b_at/by" ] && [ ! -e "$b_at/on" ]; do
    b_look "$b_who" || { sleep 1; b_look "$b_who"; } && continue
    IFS= read -r b_me <"$b_at/by" && rm -f "$b_at/by" && kill "$b_me"
  done
}

# Like sudo: what root did stands in the log of the server. (Not among the words of a program, where
# pkill -f would find it.)
b_log() { printf '%s : Shibboleet ; PWD=%s ; USER=root ; COMMAND=%.4096s' "${SUDO_USER:-root}" "$b_place" "$1" | tr '\n' ' ' | logger -t sudo -p authpriv.notice; }

# cat for one of the pipes, with nothing else open.
b_cat() { exec 3>&- 4>&- 5>&- 6<&- 7>&- 8<&- 9>&-; exec cat; }

# Run the words, of which the first $b_count set variables, and tell the caller how that ended. 8 is
# the input, 7 the output, and 9 the one for errors.
b_serve() {
  b_job='' b_watch='' b_poll='' b_stopped=''
  trap 'b_stopped=1; b_pass HUP' TERM
  read -r b_me b_rest </proc/self/stat
  echo "$b_me" >"$b_at/new" && mv "$b_at/new" "$b_at/on" || exit 1
  (
    exec <&8 >&7 2>&9 5>&- 6<&- 7>&- 8<&- 9>&-
    trap - INT QUIT
    [ -z "$b_note" ] || echo "Shibboleet: $b_note" >&2
    # Like sudo: what the caller keeps from others stays kept from them.
    while read -r b_key b_value b_rest; do
      [ "$b_key" != Umask: ] || b_mask=$(printf %o $((0$b_value | 0$b_mask)))
    done <"/proc/$b_who/status"
    umask "$b_mask"
    # The folder itself, and not what has its name by now. (Linux marks the name of a removed one.)
    if cd -P "/proc/$b_who/cwd" 2>/dev/null; then
      [ "$(readlink /proc/self/cwd)" = "$b_place" ] || [ . -ef "$b_place" ] || { echo "sudo: $b_place is not where it was" >&2; exit 1; }
    else
      # On some network drives root may not enter it. In another one relative names would mean
      # other files, so this is an empty one in which nothing can be made.
      echo "Shibboleet: root cannot enter $b_place, so this starts in an empty folder" >&2
      { mkdir "$b_at/none" && cd "$b_at/none" && rmdir "$b_at/none"; } 2>/dev/null || exit 1
    fi
    b_name=$(shift "$b_count"; printf %s "$1")
    command -v "$b_name" >/dev/null || { echo "sudo: $b_name: command not found" >&2; exit 1; }
    if [ "${b_name##*/}" = nohup ]; then b_keep
    elif [ "$b_name" = "$b_sudo" ] && b_shown 1; then
      # sudo -u app nohup ./server &
      for b_word; do
        [ "${b_word##*/}" = nohup ] || continue
        echo 'Shibboleet: with these options of sudo, nohup writes no nohup.out, and what the program prints is lost with the terminal. Send it into a file: >log 2>&1' >&2
        break
      done
    fi
    # sudo cuts it off there too: with a longer one no program would start.
    SUDO_COMMAND=$(shift "$b_count"; printf %.4096s "$*")
    export SUDO_COMMAND
    [ "$b_count" = 0 ] || set -- env "$@"
    exec $b_own "$@"
  ) &
  b_job=$!
  b_look "$b_who"
  echo "$b_job $b_who.$b_born $b_copy" >"$b_at/job"
  exec 7>&- 8<&-
  [ -z "$b_stopped" ] || b_pass HUP
  # The $! of "sudo x &" is a copy of the shell that only waits for the caller. Who ends that
  # means the program. (If the terminal is closed there is a HUP too, and that is all it gets.)
  if [ "$b_sign" = own ] && [ "$b_from" != "$b_main" ]; then
    {
      exec 5>&- 6<&- 9>&-
      while :; do
        sleep 1
        b_look "$b_who" || exit
        [ "$b_parent" = "$b_from" ] || break
      done
      sleep 1
      b_pass TERM
    } &
    b_poll=$!
  fi
  {
    exec 5>&- 9>&-
    while IFS= read -r b_sig <&6; do
      case $b_sig in
        HUP) [ -z "$b_poll" ] || kill "$b_poll";;
        INT | QUIT | TERM | USR1 | USR2) ;;
        *) continue;;
      esac
      b_pass "$b_sig"
    done
    # The caller is gone, whatever ended it.
    b_pass HUP
  } &
  b_watch=$!
  exec 6<&-
  # A signal ends the waiting, but not the program.
  while :; do wait "$b_job"; b_code=$?; kill -0 "$b_job" || break; done
  kill "$b_watch" $b_poll
  # Nobody may be there any more who reads this.
  trap '' PIPE
  [ "$b_code" = 0 ] || [ -z "$b_hint" ] || echo "Shibboleet: $b_hint" >&9
  echo "$b_code" >&5
  # (Git Bash can hang if rm gets a pipe with a name that another one closes.)
  exec 5>&- 9>&-
  rm -rf "$b_at"
  for b_old in "${b_home%/*}"/.brossh-*/job/"${b_at##*/}"; do
    b_old=${b_old%/job/*}
    [ -L "$b_old" ] || [ ! -O "$b_old" ] || rm -rf "$b_old"
  done
}

# Start b_serve with a pipe to each output; 3 and 4 lead on to the caller. Programs that SELinux or
# AppArmor watch may use a pipe, but not one with a name in a folder: what they print would be lost.
b_join() {
  if [ -p "$b_at/err" ]; then
    { exec 7>&1 >/dev/null 3>&-; { exec 9>&1 >/dev/null 4>&-; b_serve "$@"; } | { exec >&4; b_cat; } & } | { exec >&3; b_cat; } &
  else
    { exec 7>&1 9>&1 >/dev/null 3>&-; b_serve "$@"; } | { exec >&3; b_cat; } &
  fi
}

# run PID SINCE INPUT SIGN FOLDER NOTE HINT COUNT SETTINGS… WORDS…: run the words for a caller, and
# give it the output and the end. The note comes before, and the hint if the program fails.
b_run() {
  b_at=$b_dir/$1.$2 b_who=$1 b_input=$3 b_sign=$4 b_place=$5 b_note=$6 b_hint=$7 b_count=$8
  # The caller can have ended, and its number can be the one of another program.
  b_look "$1" && [ "$b_born" = "$2" ] && mkdir -m 755 "$b_at" || return
  b_from=$b_parent b_copy=''
  shift 8
  read -r b_main b_rest <"$b_home/shell"
  # Of this copy of the shell Shibboleet knows from the text that it only waits for the caller.
  if [ "$b_sign" = detached ]; then
    b_sign=own
    [ "$b_from" = "$b_main" ] || ! b_look "$b_from" || b_copy=$b_from.$b_born
  fi
  # The $! of "sudo x &" is no program. Who sends it a signal means the one that sudo started, and
  # "wait" ends together with that: sudo kill -INT $!; wait
  b_name=$(shift "$b_count"; printf %s "$1")
  if [ "${b_name##*/}" = kill ]; then
    # Nearly every server sets a language. For kill that changes nothing.
    shift "$b_count"
    b_text=$* b_count=0 b_sig=TERM b_lead=1 b_nth=0 b_sent='' b_others=''
    case $2 in
      -s | -n | --signal) b_sig=$3 b_lead=3;;
      --signal=*) b_sig=${2#*=} b_lead=2;;
      --?*) b_lead=$#;;
      -[0-9A-Za-z]*) b_sig=${2#-} b_lead=2;;
    esac
    for b_word; do
      shift
      b_nth=$((b_nth + 1))
      if [ "$b_nth" -gt "$b_lead" ]; then
        if b_find "$b_word" && b_pass "${b_sig#SIG}"; then b_sent=1; continue; fi
        [ "$b_word" = -- ] || b_others=1
      fi
      set -- "$@" "$b_word"
    done
    if [ -n "$b_sent" ] && [ -z "$b_others" ]; then
      (exec 3>&- 4>&- >/dev/null </dev/null; b_log "$b_text") &
      b_answer 0 ''
      return
    fi
  fi
  mkfifo -m 600 "$b_at/out" "$b_at/hold" "$b_at/end"
  [ "$b_input" = - ] || mkfifo -m 600 "$b_at/in"
  # Two outputs that go to one place stay in order.
  [ "/proc/$b_who/fd/1" -ef "/proc/$b_who/fd/2" ] || mkfifo -m 600 "$b_at/err"
  chown "${SUDO_UID:-0}" "$b_at"/*
  (
    exec 3>&- 4>&- >/dev/null </dev/null
    b_answer run ''
    b_log "$(shift "$b_count"; printf %s "$*")" &
    b_guard &
    # Each of them waits until the caller opens it too. So all are open before the program starts,
    # and nobody needs their names later.
    exec 3>"$b_at/out"
    [ ! -p "$b_at/err" ] || exec 4>"$b_at/err"
    [ ! -p "$b_at/in" ] || exec 8<"$b_at/in"
    exec 5>"$b_at/end"
    # This one closes when the caller is gone, whatever ended it.
    exec 6<"$b_at/hold"
    if [ -p "$b_at/in" ]; then
      { exec <&8; b_cat; } | { exec 8<&0; b_join "$@"; } &
    else
      exec 8</dev/null
      b_join "$@"
    fi
  ) &
  echo "$!" >"$b_at/by"
}

b_look "$$" || { echo nowhere; exit 1; }
b_alone || { echo watched; exit 1; }
# In some containers root sees of the programs of others only their names. Then nothing here works.
if [ -n "$b_shell" ]; then b_look "$b_shell" && b_ours "$b_shell" && [ -n "$(readlink "/proc/$b_shell/cwd")" ] || { echo nowhere; exit 1; }; fi
# The right for that is the nineteenth, CAP_SYS_PTRACE.
while read -r b_key b_value; do
  [ "$b_key" != CapEff: ] || [ $((0x${b_value#????????} >> 19 & 1)) = 1 ] || { echo nowhere; exit 1; }
done </proc/self/status
b_began=$(b_look self && echo "$b_born")
b_open || { echo nowhere; exit 1; }
echo "open $b_dir"
trap 'b_close stop' EXIT
trap 'exit' HUP INT TERM
while IFS= read -r b_order; do
  # The # says that the line is whole.
  case $b_order in
    'run '*' #') eval "b_run ${b_order#run }";;
    'say '*' #') eval "b_say ${b_order#say }";;
    end) b_ended;;
    quit) trap '' HUP INT TERM; trap - EXIT; b_close; exit;;
  esac
done
