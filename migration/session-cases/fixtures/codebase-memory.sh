set -eu

# The version probe and the index outlast the client's attach, so every recording sees the server
# start and the index finish as frames after the attach, never inside its snapshot.
if [ "${1:-}" = --version ]; then
  sleep 0.2
  printf '%s\n' 'codebase-memory-mcp 0.11.0'
  exit
fi
test "$#" = 0
initialized=0
indexed=0

# A query takes longer than the daemon's 25 ms projection interval, so the order of frames in a
# recording does not depend on which side of that interval a reply lands.

reply() {
  printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$1"
}

while IFS= read -r line; do
  id=${line#*'"id":'}
  id=${id%%,*}
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"0.11.0"}}}\n' "$id"
      ;;
    *'"method":"notifications/initialized"'*) initialized=1 ;;
    *'"method":"tools/call"'*)
      test "$initialized" = 1
      case "$line" in
        *'"name":"index_repository"'*) sleep 0.2; indexed=1; reply '{\"project\":\"fixture\",\"nodes\":1}' ;;
        *'"name":"list_projects"'*) test "$indexed" = 1; reply '{\"projects\":[]}' ;;
        *'"name":"search_graph"'*)
          test "$indexed" = 1
          sleep 0.1
          reply '{\"results\":[{\"name\":\"answer\",\"label\":\"Function\",\"file\":\"src/lib.rs\",\"qualified_name\":\"lib.answer\"}]}'
          ;;
        *'"name":"get_code_snippet"'*) test "$indexed" = 1; reply '{\"source\":\"fn answer() -> u32 { 42 }\"}' ;;
        *'"name":"search_code"'*) test "$indexed" = 1; sleep 0.1; reply '{\"results\":[{\"path\":\"src/lib.rs\",\"line\":1}]}' ;;
        *) exit 2 ;;
      esac
      ;;
    *) exit 3 ;;
  esac
done
