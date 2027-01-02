#!/bin/sh
# Tests of `start.sh` and `end.sh`, which run in a sandbox, with programs that stand in for Claude Code. They need Linux,
# and neither a sandbox nor a sign-in:
#
#   sh crates/hub/tests/inside.sh
#
# What only root can set up is left out where sudo asks for a password.
cd "$(dirname "$0")/../src/inside" || exit 1
start=$(cat start.sh) end=$(cat end.sh)
HOME=$(mktemp -d)
export HOME
unset CLAUDE_CONFIG_DIR
failed=0
n=0

check() { # <what> <expected> <got>
    if [ "$2" = "$3" ]; then
        echo "ok      $1"
    else
        printf 'FAILED  %s\n  expected: %s\n  got:      %s\n' "$1" "$2" "$3"
        failed=1
    fi
}
program() { # <name>, and what it does on stdin
    { echo '#!/bin/sh'; cat; } >"$HOME/$1"
    chmod +x "$HOME/$1"
}
another() {
    n=$((n + 1))
    id=conversation-$n
}
# A start whose input stays open until `hang_up`.
begin() {
    rm -f "$HOME/in"
    mkfifo "$HOME/in"
    # Or what the last one said could be taken for this one's.
    : >"$HOME/out"
    sh -c "$start" hub-start "$id" "$@" <"$HOME/in" >"$HOME/out" 2>"$HOME/err" &
    started=$!
    exec 5>"$HOME/in"
}
role() { printf '%s\n' "$(printf '%s' "${1:-Be good.}" | base64 | tr -d '\n')" >&5; }
hang_up() { exec 5>&-; wait "$started"; code=$?; }
until_said() {
    for _ in $(seq 200); do
        grep -q "$1" "$HOME/out" && return
        sleep 0.05
    done
    check "says $1" "$1" "$(cat "$HOME/out")"
}
until_running() { # <how many> <command line>
    for _ in $(seq 200); do
        [ "$(pgrep -fxc "$2")" = "$1" ] && return
        sleep 0.05
    done
    check "$1 of $2 are running" "$1" "$(pgrep -fxc "$2")"
}
finish() { sh -c "$end" hub-end "$id" 5>&- | head -1; }

# Says what it was given, until its input is closed.
program echoes <<'X'
echo "key: $ANTHROPIC_API_KEY$ANTHROPIC_AUTH_TOKEN"
while [ $# -gt 0 ]; do [ "$1" = --append-system-prompt-file ] && cat "$2"; echo " argument: $1"; shift; done
while IFS= read -r l; do echo "read: $l"; [ "$l" = stop ] && printf half && exit 3; done
exit 0
X

another
ANTHROPIC_API_KEY=a ANTHROPIC_AUTH_TOKEN=b begin "$HOME/echoes" "two words" 'quote " $HOME'
until_said hub_ready
check "says that it is ready before it reads anything" '{"type":"hub_ready"}' "$(cat "$HOME/out")"
role "$(printf 'Räkna "rätt"\nalltid')"
printf 'one \\ two\nthree\n' >&5
until_said "read: three"
check "the program gets its instructions, its arguments and every line, and no key" \
    "$(printf 'key: \n argument: two words\n argument: quote " $HOME\nRäkna "rätt"\nalltid argument: --append-system-prompt-file\n argument: %s\nread: one \\ two\nread: three' "$HOME/.hub/$id.role")" \
    "$(tail -n +2 "$HOME/out")"
check "a second start is refused" 75 "$(sh -c "$start" hub-start "$id" true </dev/null >"$HOME/out2" 2>/dev/null 5>&-; echo $?)"
check "and never says that it is ready" "" "$(cat "$HOME/out2")"
hang_up
check "it ends with the program when the input is closed" 0 "$code"
check "and says so" '{"type":"hub_ended","code":0}' "$(tail -1 "$HOME/out")"
check "nothing is left then" "hub free none" "$(finish)"

another
begin "$HOME/echoes"
until_said hub_ready
role
echo stop >&5
until_said hub_ended
check "how the program ended is a line of its own" '{"type":"hub_ended","code":3}' "$(tail -1 "$HOME/out")"
echo more >&5
sleep 0.3
check "it reads on after that" yes "$(kill -0 "$started" 2>/dev/null && echo yes)"
hang_up
check "until the input is closed, and ends as the program did" 3 "$code"

another
sh -c "$start" hub-start "$id" no-such-program </dev/null >"$HOME/out" 2>/dev/null
check "a program that isn't there" 127 $?
check "is told of before it is ready" "" "$(cat "$HOME/out")"

# At work, so it doesn't notice that its input has closed.
program works <<'X'
echo at work; sleep 60 & wait
X
another
begin "$HOME/works"
until_said hub_ready
role
until_said "at work"
check "what is left is ended" "hub ended none" "$(finish)"
check "with what it had started" "" "$(pgrep -fx "sleep 60")"
hang_up
sh -c "$start" hub-start "$id" true </dev/null >"$HOME/out2" 2>/dev/null 5>&-
check "and then another can start" '{"type":"hub_ready"}' "$(head -1 "$HOME/out2")"
check "but doesn't run without its instructions" '{"type":"hub_ended","code":1}' "$(tail -1 "$HOME/out2")"

program stubborn <<'X'
trap '' TERM; echo at work; while :; do sleep 1; done
X
another
begin "$HOME/stubborn"
until_said hub_ready
role
until_said "at work"
check "what doesn't end when asked to is killed" "hub killed none" "$(finish)"
hang_up

# As a shell starts things, and as a program that lets them inherit no files.
program leaves <<'X'
setsid sleep 61 >/dev/null 2>&1 </dev/null &
setsid sleep 61 >/dev/null 2>&1 </dev/null 9>&- &
echo left it; [ "$1" != works ] || { trap '' TERM; while :; do sleep 1; done; }
X
another
begin "$HOME/leaves"
until_said hub_ready
role
until_said hub_ended
check "what it left running ends with it" "" "$(pgrep -fx "sleep 61")"
hang_up
check "so nothing is left" "hub free none" "$(finish)"

# It starts more while the script looks for what it left.
program starts-more <<'X'
setsid sh -c 'while :; do sleep 64 & sleep 0.002; done' >/dev/null 2>&1 </dev/null 9>&- &
sleep 0.2
X
for _ in 1 2 3 4 5; do
    another
    begin "$HOME/starts-more"
    until_said hub_ready
    role
    until_said hub_ended
    more=$(pgrep -fc "sleep 64")
    hang_up
    [ "$more" = 0 ] || break
done
check "nor does what that starts meanwhile go on" 0 "$more"
pkill -KILL -f "sleep 64"

another
begin "$HOME/leaves" works
until_said hub_ready
role
until_said "left it"
# Until then they have the program's name, and would be killed with it.
until_running 2 "sleep 61"
kill -KILL "$started"
pkill -KILL -f "$HOME/leaves"
hang_up 2>/dev/null
check "when all was killed, what it had started is still there" 2 "$(pgrep -fxc "sleep 61")"
check "one of them has the conversation" 75 "$(sh -c "$start" hub-start "$id" true </dev/null >/dev/null 2>&1; echo $?)"
check "and both are ended" "hub ended none" "$(finish)"
check "for certain" "" "$(pgrep -fx "sleep 61")"

another
HUB_CONVERSATION=$id sleep 63 &
until_running 1 "sleep 63"
check "what has only the mark is ended as well" "hub ended none" "$(finish)"
check "for certain" "" "$(pgrep -fx "sleep 63")"

if sudo -n true 2>/dev/null; then
    another
    sudo -n sh -c "exec 9>>'$HOME/.hub/$id.lock'; flock 9; echo held; exec sleep 62" >"$HOME/out" &
    until_said held
    check "what can't be ended is told of" "hub held" "$(finish)"
    sudo -n pkill -f "sleep 62"
    sudo -n rm -f "$HOME/.hub/$id.lock"
else
    echo "skipped what can't be ended, since sudo asks for a password"
fi

another
project=$HOME/.claude/projects/-c-Workspace-x
mkdir -p "$project"
check "no transcript is said in so many words" "hub free none" "$(finish)"
printf '{"a":1}\r\n\0{"half' >"$project/$id.jsonl"
printf 'hub free 16\n{"a":1}\r\n\0{"half' >"$HOME/expected"
sh -c "$end" hub-end "$id" >"$HOME/got"
check "a transcript comes byte for byte" same "$(cmp "$HOME/expected" "$HOME/got" && echo same)"
CLAUDE_CONFIG_DIR=$HOME/other
export CLAUDE_CONFIG_DIR
check "Claude Code's folder can be another" "hub free none" "$(finish)"
unset CLAUDE_CONFIG_DIR
if [ "$(id -u)" != 0 ]; then
    chmod 000 "$HOME/.claude/projects"
    check "one that can't be looked for is no answer" "" "$(finish 2>/dev/null)"
    chmod 700 "$HOME/.claude/projects"
    another
    chmod 000 "$project"
    check "nor one where a project can't be looked in" "" "$(finish 2>/dev/null)"
    chmod 700 "$project"
    chmod 000 "$HOME/.claude"
    check "nor one where nothing can" "" "$(finish 2>/dev/null)"
    chmod 700 "$HOME/.claude"
fi

rm -rf "$HOME"
exit $failed
