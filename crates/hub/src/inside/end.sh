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

# Whoever has the file open has the lock: Claude Code, and what it started and left behind.
signal() {
    for open in /proc/[0-9]*/fd/*; do
        if [ "$open" -ef "$lock" ]; then
            pid=${open#/proc/}
            kill "-$1" "${pid%%/*}" 2>/dev/null
        fi
    done
}

settle() {
    flock -n "$lock" true && how=free && return
    signal TERM
    flock -w 10 "$lock" true && how=ended && return
    # Again, for what was started meanwhile.
    for _ in 1 2 3; do
        signal KILL
        flock -w 2 "$lock" true && how=killed && return
    done
    return 1
}

settle || {
    echo "hub held"
    exit 1
}

all=${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects
if [ -e "$all" ]; then
    # Or the loop would find nothing, as when there is none.
    ls "$all" >/dev/null || exit 1
fi
for file in "$all"/*/"$id.jsonl"; do
    if [ -f "$file" ]; then
        size=$(wc -c <"$file") || exit 1
        echo "hub $how $((size))"
        exec head -c "$((size))" "$file"
    fi
done
echo "hub $how none"
