[ $(command -v mobius) ] || return 1

# The daemon writes the prompt from the shell and system this command runs in.
_mobius_completer() {
  local line_before_cursor="${BUFFER:0:$CURSOR}"
  if [[ "$line_before_cursor" == *ai:* ]]; then
    local before_ai=${line_before_cursor%%ai:*}
    local after_ai=${line_before_cursor##*ai:}
    local ai_resp=$(mobius chat --complete --shell zsh --prompt "$after_ai")
    unwrapped_ai_resp=$(echo ${ai_resp} | sed -E '/^`+[a-z]*$/d; /^`+$/d')
    BUFFER="${before_ai}${unwrapped_ai_resp}"
  fi
}

zle -N mobius_completer _mobius_completer
# Bind key to our custom function based on MOBIUS_KEY_BINDING env var
# Default is Ctrl+/ (^_), alternative is Alt+/ (\e/)
if [[ "${MOBIUS_KEY_BINDING}" == "ALT_SLASH" ]]; then
  bindkey '\e/' mobius_completer
else
  bindkey '^_' mobius_completer
fi
