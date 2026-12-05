child_pid=
heartbeat_pid=

write_heartbeat() {
  timestamp=$(date +%s)
  tmp_path="$marker_path.$$.$timestamp.tmp"
  printf '%s\n%s\n%s\n%s\n' "$job_id" "$process_token" "$$" "$timestamp" > "$tmp_path"
  mv "$tmp_path" "$marker_path"
}

heartbeat() {
  trap '' TERM INT HUP
  while kill -0 "$$" 2>/dev/null; do
    write_heartbeat || rm -f "$tmp_path" 2>/dev/null
    sleep 1
  done
}

stop_heartbeat() {
  if [ -n "$heartbeat_pid" ]; then
    kill -KILL "$heartbeat_pid" 2>/dev/null
    wait "$heartbeat_pid" 2>/dev/null
    heartbeat_pid=
  fi
}

write_completion() {
  status="$1"
  exit_code="$2"
  signal_name="$3"
  completed_at=$(($(date +%s) * 1000))
  if [ "$signal_name" = "null" ]; then
    signal_json=null
  else
    signal_json="\"$signal_name\""
  fi
  tmp_path="$completion_path.$$.$completed_at.tmp"
  cat > "$tmp_path" <<EOF
{
  "id": "$job_id",
  "status": "$status",
  "startedAt": $started_at,
  "updatedAt": $completed_at,
  "pid": $$,
  "exitCode": $exit_code,
  "signal": $signal_json,
  "completedAt": $completed_at
}
EOF
  mv "$tmp_path" "$completion_path"
}

terminate() {
  signal_name="$1"
  short_signal=${signal_name#SIG}
  if [ -n "$child_pid" ]; then
    kill -"$short_signal" "$child_pid" 2>/dev/null
    wait "$child_pid" 2>/dev/null
  fi
  stop_heartbeat
  write_completion killed null "$signal_name"
  exit 143
}

trap 'terminate SIGTERM' TERM
trap 'terminate SIGINT' INT
trap 'terminate SIGHUP' HUP

heartbeat &
heartbeat_pid=$!

sh "$command_path" >> "$output_path" 2>&1 &
child_pid=$!
wait "$child_pid"
exit_code=$?
trap - TERM INT HUP
stop_heartbeat

if [ ! -f "$completion_path" ]; then
  if [ "$exit_code" -eq 0 ]; then
    write_completion completed "$exit_code" null
  else
    write_completion failed "$exit_code" null
  fi
fi
exit "$exit_code"
