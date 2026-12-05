if command -v setsid >/dev/null 2>&1; then
  nohup setsid sh "$runner" "$token" >/dev/null 2>&1 < /dev/null &
  pid="$!"
  process_group="$pid"
  printf 'group:%s:%s\n' "$pid" "$pid"
else
  set -m 2>/dev/null || true
  nohup sh "$runner" "$token" >/dev/null 2>&1 < /dev/null &
  pid="$!"
  process_group=$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ')
  if [ -z "$process_group" ]; then
    process_group=$(ps -l -p "$pid" 2>/dev/null | {
      IFS= read -r header
      IFS= read -r row
      set -- $row
      printf '%s\n' "${3:-}"
    })
  fi
  if [ "$process_group" = "$pid" ]; then
    printf 'group:%s:%s\n' "$pid" "$process_group"
  else
    kill "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null
    printf '%s\n' 'Unable to create a detached process group' >&2
    exit 1
  fi
fi
