# Runs in a sandbox: starts Claude Code for one conversation, and only if nothing else there has it.
#
#   sh -c <this> hub-start <conversation> <program> <its arguments>...
#
# The first line that it writes says that it is ready. Until then the hub writes nothing, since sbx can hang when what it
# runs ends with input on its way. For the same reason it reads on when Claude Code has ended, until the hub closes the
# input. The first line that it reads is the instructions for the session, in base64.
id=$1
shift
umask 077
mkdir -p "$HOME/.hub" || exit 1
# Claude Code and what it starts inherit this, so the lock is free first when all of them are gone. See end.sh.
exec 9>>"$HOME/.hub/$id.lock" || exit 1
flock -w 5 9 || {
    echo "Something in the sandbox still has this conversation." >&2
    exit 75
}
command -v "$1" >/dev/null || {
    echo "$1 was not found in the sandbox." >&2
    exit 127
}
# A key would outrank the subscription's sign-in. The others change how a session runs.
unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDECODE NO_COLOR
echo '{"type":"hub_ready"}'
role=$HOME/.hub/$id.role
if IFS= read -r line && printf %s "$line" | base64 -d >"$role"; then
    "$@" --append-system-prompt-file "$role"
    code=$?
else
    echo "The session's instructions did not arrive." >&2
    code=1
fi
# What was written last may be half a line.
printf '\n{"type":"hub_ended","code":%d}\n' "$code"
cat >/dev/null
exit "$code"
