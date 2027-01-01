command -v mobius >/dev/null 2>&1 || return 1

# The daemon writes the prompt from the shell and system this command runs in.
_mobius_completer() {
  # Get the command line up to the cursor position
  local line_before_cursor="${READLINE_LINE:0:$READLINE_POINT}"

  # Check if the text contains "ai:"
  if [[ "$line_before_cursor" == *ai:* ]]; then
    # Extract parts before and after "ai:"
    local before_ai="${line_before_cursor%%ai:*}"
    local after_ai="${line_before_cursor#*ai:}"

    # Run the mobius command with the text after "ai:"
    local ai_resp=$(mobius chat --complete --shell bash --prompt "$after_ai")
    unwrapped_ai_resp=$(echo ${ai_resp} | sed -E '/^`+[a-z]*$/d; /^`+$/d')

    # Reconstruct the command line
    READLINE_LINE="${before_ai}${unwrapped_ai_resp}${READLINE_LINE:$READLINE_POINT}"
    # Place cursor after the inserted text
    READLINE_POINT=$((${#before_ai} + ${#unwrapped_ai_resp}))
  fi
}

# Bind key to our custom function based on MOBIUS_KEY_BINDING env var
# Default is Ctrl+/ (\C-_), alternative is Alt+/ (\e/)
if [[ "${MOBIUS_KEY_BINDING}" == "ALT_SLASH" ]]; then
  bind -x '"\e/": _mobius_completer'
else
  bind -x '"\C-_": _mobius_completer'
fi
