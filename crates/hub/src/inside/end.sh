# Runs in a sandbox: ends what is left of a conversation's last process, and gives the conversation's transcript.
#
#   sh -c <this> hub-end <conversation>
#
# Its first line is the answer, and the transcript follows with exactly that many bytes:
#
#   hub <free | ended | killed> <bytes | none>     nothing has the conversation any more
#   hub held                                       something still does
#
# `none` is only said when there is no transcript. Without an answer nothing is known.
id=$1
umask 077
mkdir -p "$HOME/.hub" || exit 1
lock=$HOME/.hub/$id.lock

# One that an earlier hub began could otherwise end what the next one starts.
exec 8>>"$lock.end" || exit 1
flock -w 20 8 || {
    echo "hub held"
    exit 1
}

# Whether there is something that Claude Code has started, or itself. It may have left something that doesn't have the
# lock. What grep ends with says nothing, since it can't read those of other users.
marked() {
    grep -lsz "^HUB_CONVERSATION=$id\$" /proc/[0-9]*/environ >"$marks"
    [ -s "$marks" ]
}

signal() {
    # Whoever has the file open has the lock.
    for open in /proc/[0-9]*/fd/*; do
        [ "$open" -ef "$lock" ] && echo "$open"
    done | cat - "$marks" | sed 's|^/proc/\([0-9]*\)/.*|\1|' | sort -u | while read -r pid; do
        kill "-$1" "$pid" 2>/dev/null
    done
}

# Whether all of it is gone within so many seconds.
gone() {
    flock -w "$1" "$lock" true || return 1
    tries=$(($1 * 5))
    while marked; do
        [ "$tries" -gt 0 ] || return 1
        tries=$((tries - 1))
        sleep 0.2
    done
}

settle() {
    marks=$HOME/.hub/$id.marks
    gone 0 && how=free && return
    marked
    signal TERM
    gone 10 && how=ended && return
    # Again, for what was started meanwhile.
    for _ in 1 2 3; do
        marked
        signal KILL
        gone 2 && how=killed && return
    done
    return 1
}

settle || {
    echo "hub held"
    exit 1
}

own=${CLAUDE_CONFIG_DIR:-$HOME/.claude}
file=
if [ -e "$own" ]; then
    # Without an error for what can't be looked in, it would seem that there is none.
    ls "$own/" >/dev/null || exit 1
    if [ -e "$own/projects" ]; then
        file=$(find "$own/projects/" -maxdepth 2 -name "$id.jsonl") || exit 1
        file=$(echo "$file" | head -1)
    fi
fi
if [ -z "$file" ]; then
    echo "hub $how none"
    exit
fi
size=$(wc -c <"$file") || exit 1
echo "hub $how $((size))"
exec head -c "$((size))" "$file"
