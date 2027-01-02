# Runs in a sandbox: says what Claude Code is signed in with there, before a session gets its first message.
#
#   sh -c <this> hub-sign-in <folder> <program>
#
# It starts Claude Code in the session's folder, asks it as the hub does at every start, and ends it. Nothing is sent to
# a model. `claude auth status` isn't enough: it misses a key in the settings of a project. The answer has the person's
# account too, so only these words of it are written, and never a key:
#
#   hub sign-in <provider> <where the token is from> <where the key is from> <plan | no-plan> <whose helper>
#
# What Claude Code doesn't say is `-`. `<whose helper>` is about the setting `apiKeyHelper`, a command that gives a key:
# `docker` when each that is set is the one that Docker's kits have, `other` when one isn't, and `-` when none was found.
# Docker's gives no key but a fixed word, which the proxy on the PC replaces with the sign-in that it has.
cd "$1" || exit 1
command -v "$2" >/dev/null || {
    echo "$2 was not found in the sandbox." >&2
    exit 127
}
# As in start.sh.
unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN CLAUDECODE NO_COLOR
# This is no session: it has neither the lock nor the mark of a conversation, so start.sh and end.sh never see it. It has
# a mark of its own, by which all of it is ended here.
mark=HUB_SIGN_IN=$$

# No hooks and no servers. It ends by itself, since its input does. If it hangs it is ended, and something that it has
# started could keep its output open, so the wait for that has a limit too.
answer=$(echo '{"type":"control_request","request_id":"hub","request":{"subtype":"initialize"}}' |
    env "$mark" timeout -k 2 30 "$2" -p --verbose --input-format stream-json --output-format stream-json \
        --no-session-persistence --strict-mcp-config --settings '{"disableAllHooks":true}' |
    timeout 35 grep -m1 '"type":"control_response"')
for _ in 1 2 3 4 5; do
    left=$(grep -lsz "^$mark\$" /proc/[0-9]*/environ)
    for open in $left; do
        pid=${open#/proc/}
        kill -KILL "${pid%%/*}" 2>/dev/null
    done
    [ -n "$left" ] || break
    sleep 0.1
done
[ -n "$answer" ] || exit 1
# In a text the quotation marks would have a backslash before them.
word() {
    found=$(printf '%s' "$answer" | grep -o "\"$1\":\"[^\"]*\"" | head -1 | cut -d'"' -f4 | tr -c 'A-Za-z0-9._/\n-' '_')
    echo "${found:--}"
}
# A sign-in that isn't for a subscription is called this.
case $(word subscriptionType) in
- | Claude_API) plan=no-plan ;;
*) plan=plan ;;
esac

# Every file that it can be set in for this folder, and the text of each such setting. Of one that is written in a way
# that isn't known it is only the name, which isn't Docker's either.
helpers() {
    own=${CLAUDE_CONFIG_DIR:-$HOME/.claude}
    at=$(pwd -P)
    set -- "$own/settings.json" "$own/settings.local.json" \
        /etc/claude-code/managed-settings.json /etc/claude-code/managed-settings.d/*.json
    while :; do
        set -- "$@" "${at%/}/.claude/settings.json" "${at%/}/.claude/settings.local.json"
        [ "$at" != / ] || break
        at=$(dirname "$at")
    done
    for file in "$@"; do
        [ ! -f "$file" ] || tr '\t\r\n' '   ' <"$file" | grep -oE '"apiKeyHelper" *(: *"[^"]*")?'
    done
}
helper=-
if [ -n "$(helpers | head -1)" ]; then
    helper=docker
    helpers | grep -qv ': *"echo proxy-managed"$' && helper=other
fi
echo "hub sign-in $(word apiProvider) $(word tokenSource) $(word apiKeySource) $plan $helper"
