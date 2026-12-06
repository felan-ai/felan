#!/bin/sh
if [ -n "$TRACE" ]; then
  case "$1" in
    --version|models) printf '%s\n' "$1" >> "$TRACE" ;;
    --input-format) printf 'launch\t%s\t%s\n' "$7" "${13-}" >> "$TRACE" ;;
  esac
fi
case "$1" in
  --version) printf '%s\n' "${VERSION-1.5.0 (fixture)}"; exit "${VERSION_CODE-0}" ;;
  models) printf '%b' "${MODELS-gemini-fixture	Gemini Fixture}"; printf '%s' "$MODEL_ERROR" >&2; exit "${MODEL_CODE-0}" ;;
  --input-format)
    [ "$2" = stream-json ] && [ "$3" = --output-format ] && [ "$4" = stream-json ] &&
      [ "$5" = --disable-slash-commands ] && [ "$6" = --model ] && [ "$8" = --agent ] &&
      [ "$9" = felan ] && [ "${10}" = --settings ] && [ "$NO_COLOR" = 1 ] || exit 65
    conversation=${13-fresh}
    printf '{"event":"init","conversation_id":"%s","init":{"agent":"%s","model":"%s"}}\n' "$conversation" "${AGENT-$9}" "$7"
    while IFS= read -r line; do
      [ -z "$TRACE" ] || printf '%s\n' "$line" >> "$TRACE"
      case "$line" in
        *'"content":"provider-'*)
          case "$line" in
            *provider-failure*) printf '{"event":"result","status":"FAILURE","error":"fixture message"}\n' ;;
            *provider-signin*) printf 'sign-in required\n' >&2; exit 7 ;;
            *provider-forbidden*)
              printf '{"event":"step_update","step_update":{"state":"DONE","step_type":"tool","tool_name":"read_file"}}\n' ;;
            *provider-wait*) printf '{"event":"step_update","step_update":{"state":"ACTIVE","step_type":"agent_response","text_delta":"Waiting"}}\n' ;;
            *)
              printf '{"event":"step_update","step_update":{"state":"ACTIVE","step_type":"agent_response","thinking_delta":"Reason","text_delta":"Hel"}}\n'
              printf '{"event":"step_update","step_update":{"state":"DONE","step_type":"agent_response","text_delta":"lo","usage":{"input_tokens":10,"output_tokens":6,"thinking_tokens":2,"cache_read_tokens":3,"total_tokens":99}}}\n'
              printf '{"event":"result","result":{"status":"SUCCESS","response":"not used","usage":{"input_tokens":999}}}\n' ;;
          esac ;;

        '{"event":"user","message":{"content":"stderr"}}') printf 'fake failure\n' >&2; exit 7 ;;
        '{"event":"user","message":{"content":"last"}}') printf '{"event":"result","status":"SUCCESS","response":"Last record"}'; exit 0 ;;
        '{"event":"user","message":{"content":"one\n\"two\" 🙂"}}')
          printf 'not JSON\n{"event":"step_update","step_update":{"state":"ACTIVE","text_delta":"🙂"}}\n'
          printf '{"event":"result","result":{"status":"SUCCESS","response":"First","usage":{"input_tokens":10}}}\n' ;;
        '{"event":"user","message":{"content":"next"}}')
          printf '{"event":"result","status":"SUCCESS","response":"Next","usage":{"input_tokens":20}}\n' ;;
        *) printf 'Unexpected input: %s\n' "$line" >&2; exit 66 ;;
      esac
    done ;;

esac
exit 64
