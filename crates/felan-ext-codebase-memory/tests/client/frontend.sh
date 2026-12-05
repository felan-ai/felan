#!/bin/sh
set -eu

case "${1:-}" in
  --version) printf '%s\n' 'codebase-memory-mcp 0.11.0'; exit ;;
  cli)
    test "$2" = --json
    test "$3" = 'quote'\''name'
    test "$4" = '{"text":"a'\''b"}'
    test "$CBM_CACHE_DIR" = "${CBM_RUNTIME_DIR%/*}/session/codebase-memory/cache"
    printf '%s\n' 'diagnostic before result' '{"content":[{"type":"text","text":"{\"oneShot\":true}"}]}'
    exit ;;
  daemon)
    test "$2" = stop
    printf '%s\n' stop >> "$CBM_RUNTIME_DIR/events"
    : > "$CBM_RUNTIME_DIR/recovered"
    exit ;;
esac

test "$#" = 0
test "$CBM_CACHE_DIR" = "${CBM_RUNTIME_DIR%/*}/agent/codebase-memory/cache"
printf '%s\n' start >> "$CBM_RUNTIME_DIR/events"
initialized=0
stats=0
deleted_oversized=0
held_id=
observer_id=

reply() {
  printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\r\n' "$id" "$1"
}

while IFS= read -r line; do
  id=${line#*'"id":'}
  id=${id%%,*}
  case "$line" in
    *'"method":"initialize"'*)
      case "$line" in
        *'"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"felan","version":"0.19.2"}'*) ;;
        *) exit 20 ;;
      esac
      printf '\357\273\277{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05"}}\r\n' "$id"
      ;;
    *'"method":"notifications/initialized"'*) initialized=1 ;;
    *'"method":"notifications/cancelled"'*)
      test -n "$held_id"
      case "$line" in
        *'"requestId":'"$held_id"','*) ;;
        *) exit 24 ;;
      esac
      printf '%s\n' "$line" >> "$CBM_RUNTIME_DIR/events"
      id=$held_id
      reply late
      held_id=
      ;;
    *'"method":"tools/call"'*)
      test "$initialized" = 1
      case "$line" in
        *'"name":"hold"'*)
          held_id=$id
          if test -n "$observer_id"; then
            id=$observer_id
            observer_id=
            reply ready
          fi
          ;;
        *'"name":"await_hold"'*)
          if test -n "$held_id"; then reply ready; else observer_id=$id; fi
          ;;
        *'"name":"hello"'*) reply '{\"greeting\":\"répo\"}' ;;
        *'"name":"tool_error"'*)
          printf '{"jsonrpc":"2.0","id":%s,"result":{"isError":true,"content":[{"type":"text","text":"\\u001b[31mfirst\\nsecond\\u001b[0m"}]}}\n' "$id"
          ;;
        *'"name":"rpc_error"'*)
          printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"missing"}}\n' "$id"
          ;;
        *'"name":"exit"'*) exit 7 ;;
        *'"name":"index_repository"'*)
          if test -f "$CBM_RUNTIME_DIR/recovered"; then
            reply '{\"project\":\"indexed\"}'
          else
            printf '{"jsonrpc":"2.0","id":%s,"result":{"isError":true,"content":[{"type":"text","text":"inspect log: %s/logs/.worker-log-Test"}]}}\n' "$id" "$CBM_CACHE_DIR"
          fi
          ;;
        *'"name":"delete_project","arguments":{"project":"../outside"}'*)
          printf '%s\n' delete >> "$CBM_RUNTIME_DIR/events"
          reply '{}'
          ;;
        *'"name":"delete_project","arguments":{"project":"oversized"}'*)
          printf '%s\n' 'delete oversized' >> "$CBM_RUNTIME_DIR/events"
          deleted_oversized=1
          reply '{}'
          ;;
        *'"name":"list_projects","arguments":{"format":"json","detail":"stats"}'*)
          stats=$((stats + 1))
          case "$stats" in
            1|3) reply '{\"projects\":[{\"size_bytes\":6},{\"size_bytes\":-7},{\"size_bytes\":\"not a size\"}]}' ;;
            2)
              if test "$deleted_oversized" = 1; then
                reply '{\"projects\":[]}'
              else
                reply '{\"projects\":[{\"size_bytes\":6},{\"size_bytes\":6}]}'
              fi
              ;;
            *) exit 21 ;;
          esac
          ;;
        *) exit 22 ;;
      esac
      ;;
    *) exit 23 ;;
  esac
done

printf '%s\n' close >> "$CBM_RUNTIME_DIR/events"
