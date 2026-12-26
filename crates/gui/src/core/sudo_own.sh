# The sudo of the shell itself while one command runs in it: it signs the calls that this shell
# makes. Any program of the command can take the place of a child of the shell and call sudo, and
# to the kernel that looks the same. But no program has the key. See sudo_helper.sh.
case $- in *[av]*) return 0;; esac
[ -e /proc/@HELPER@ ] || return 0
case $(LC_ALL=C; export LC_ALL; type printf) in *builtin*) ;; *) return 0;; esac
case $(LC_ALL=C; export LC_ALL; type sudo) in *function*) return 0;; esac
case $(alias sudo) in '' | *"'sudo '") ;; *) return 0;; esac
__brossh_own='(
  { set +x; [ -p @DIR@/ask ] && [ -e /proc/@HELPER@ ] && IFS=" " read -r b_me b_rest </proc/self/stat && printf "%s\n" "@KEY@ $b_me" >@DIR@/ask; } 2>/dev/null && exec @DIR@/sudo "$@"
  exec sudo "$@"
)'
if [ -n "${ZSH_VERSION-}" ]; then functions[sudo]=$__brossh_own; else eval "sudo() $__brossh_own"; fi
__brossh_own=1
printf '%s\n' '@KEY@ ready' >@DIR@/ask
