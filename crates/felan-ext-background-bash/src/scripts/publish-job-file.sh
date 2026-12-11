publish_job_file() (
  destination=$1
  temporary=$2
  shift 2
  replace=
  if [ -e "$destination" ] || [ -L "$destination" ]; then
    [ -f "$destination" ] && [ ! -L "$destination" ] || exit 1
    replace=1
    umask 077
  fi
  set -C
  : > "$temporary" || exit 1
  set +C
  trap 'rm -f "$temporary"' EXIT
  if [ -n "$replace" ]; then
    cp -p "$destination" "$temporary" || exit 1
  fi
  "$@" > "$temporary" && mv -f "$temporary" "$destination" || exit 1
  trap - EXIT
)
