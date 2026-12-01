#!/bin/sh
# Minimal ACP v1 agent stub for tests: newline-delimited JSON-RPC on stdio.
#
# It answers `initialize` (protocol v1, agent info and capabilities, one auth
# method), `authenticate`, `session/new` (a session with two advertised models
# plus an `available_commands_update`), and one full `session/prompt` turn: a
# message chunk, a tool call, a `session/request_permission` whose allow answer
# it echoes back in a second chunk, then `stopReason: end_turn`. It never opens
# a network connection, so tests can drive the real ACP machinery against it.
#
# The JSON lines below are recorded verbatim in the Rust tests that replay them
# through the protocol state machine (`providers::acp` tests); keep both sides
# in sync when editing.
while IFS= read -r frame; do
  case "$frame" in
    *'"method":"initialize"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"Stub ACP Agent","version":"0.1.0"},"agentCapabilities":{"loadSession":true,"promptCapabilities":{"text":true}},"authMethods":[{"id":"stub-signin","name":"Stub sign-in"}]}}'
      ;;
    *'"method":"authenticate"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":7,"result":{}}'
      ;;
    *'"method":"session/new"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"stub-session","agentInfo":{"name":"Stub ACP Agent","version":"0.1.0"},"configOptions":[{"id":"model","category":"model","type":"select","currentValue":"stub-a","options":[{"value":"stub-a","name":"Stub A"},{"value":"stub-b","name":"Stub B"}]}]}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"stub-session","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"review","description":"Review the stub transcript","input":{"hint":"[focus]"}}]}}}'
      ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"stub-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Stub agent hello"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"stub-session","update":{"sessionUpdate":"tool_call","toolCallId":"stub-tool-1","title":"Read stub input","kind":"read","status":"in_progress","rawInput":{"path":"stub-input.txt"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{"sessionId":"stub-session","toolCall":{"toolCallId":"stub-tool-1","title":"Read stub input","kind":"read"},"options":[{"optionId":"proceed-once","name":"Allow once","kind":"allow_once"},{"optionId":"decline-once","name":"Decline","kind":"reject_once"}]}}'
      IFS= read -r permission_reply || exit 1
      case "$permission_reply" in
        *'"optionId":"proceed-once"'*)
          printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"stub-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Stub agent acknowledged proceed-once"}}}}'
          ;;
        *)
          printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"stub-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Stub agent saw no allow answer"}}}}'
          ;;
      esac
      printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
      ;;
    *'"method":"session/cancel"'*)
      exit 0
      ;;
  esac
done
