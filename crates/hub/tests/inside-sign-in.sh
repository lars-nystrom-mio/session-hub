#!/bin/sh
# Tests of `sign-in.sh`, which runs in a sandbox, with a program that stands in for Claude Code. They need Linux, and
# neither a sandbox nor a sign-in:
#
#   sh crates/hub/tests/inside-sign-in.sh
cd "$(dirname "$0")/../src/inside" || exit 1
ask=$(cat sign-in.sh)
HOME=$(mktemp -d)
export HOME
unset CLAUDE_CONFIG_DIR
failed=0
work=$HOME/work
mkdir -p "$work/.claude" "$work/sub" "$HOME/.claude"

check() { # <what> <expected> <got>
    if [ "$2" = "$3" ]; then
        echo "ok      $1"
    else
        printf 'FAILED  %s\n  expected: %s\n  got:      %s\n' "$1" "$2" "$3"
        failed=1
    fi
}
# Claude Code, which answers with this account.
says() {
    cat >"$HOME/claude" <<END
#!/bin/sh
IFS= read -r asked
case \$asked in *'"subtype":"initialize"'*) ;; *) exit 1 ;; esac
echo '{"type":"system","subtype":"other"}'
echo '{"type":"control_response","response":{"response":{"commands":[{"description":"a \"tokenSource\":\"text\""}],"account":{$1}}}}'
echo "\$PWD \${ANTHROPIC_API_KEY-none} \${ANTHROPIC_AUTH_TOKEN-none}" >"$HOME/ran"
$2
END
    chmod +x "$HOME/claude"
}
answer() { # <folder>
    ANTHROPIC_API_KEY=a ANTHROPIC_AUTH_TOKEN=b sh -c "$ask" hub-sign-in "${1:-$work}" "$HOME/claude"
}

says '"email":"a@example.com","subscriptionType":"Claude Max","apiProvider":"firstParty"'
check "a plan, and nothing else of the account" "hub sign-in firstParty - - plan -" "$(answer)"
check "it runs in the folder, without a key" "$work none none" "$(cat "$HOME/ran")"
says '"subscriptionType":"Claude API","apiProvider":"firstParty"'
check "a sign-in without a plan" "hub sign-in firstParty - - no-plan -" "$(answer)"
says '"tokenSource":"a b\nc","apiProvider":"firstParty"'
check "an answer is always six words" 7 "$(answer | wc -w | tr -d ' ')"

says '"tokenSource":"apiKeyHelper","apiKeySource":"apiKeyHelper","apiProvider":"firstParty"'
by="hub sign-in firstParty apiKeyHelper apiKeyHelper no-plan"
check "a helper that isn't found" "$by -" "$(answer)"
printf '{\n  "apiKeyHelper": "echo proxy-managed",\n  "x": 1\n}\n' >"$HOME/.claude/settings.json"
check "Docker's helper" "$by docker" "$(answer)"
echo '{"apiKeyHelper":"cat key; echo proxy-managed"}' >"$work/.claude/settings.local.json"
check "another beside it" "$by other" "$(answer)"
check "also for a folder in the repository" "$by other" "$(answer "$work/sub")"
echo '{"apiKeyHelper":"echo \"proxy-managed\""}' >"$work/.claude/settings.local.json"
check "only the exact words are Docker's" "$by other" "$(answer)"
printf '{"apiKeyHelper"\t:\r\n\t"x"}' >"$work/.claude/settings.local.json"
check "however it is written" "$by other" "$(answer)"
echo '{"apiKeyHelper":["x"]}' >"$work/.claude/settings.local.json"
check "also in a way that isn't known" "$by other" "$(answer)"
rm "$work/.claude/settings.local.json"
mkdir "$HOME/own"
echo '{"apiKeyHelper":"x"}' >"$HOME/own/settings.json"
check "Claude Code's folder can be another" "$by other" "$(CLAUDE_CONFIG_DIR=$HOME/own answer)"

rm "$HOME/.claude/settings.json"
says '"apiProvider":"firstParty"' 'sleep 71 & setsid sleep 71 & exec sleep 71'
check "what it leaves is ended" "hub sign-in firstParty - - no-plan -" "$(answer)"
check "for certain" "" "$(pgrep -fx "sleep 71")"
printf '#!/bin/sh\nsetsid sleep 72 &\nexec sleep 72\n' >"$HOME/claude"
ask=$(printf '%s' "$ask" | sed 's/timeout -k 2 30/timeout -k 2 1/; s/timeout 35/timeout 2/')
check "one that hangs is no answer" "" "$(answer)"
check "and is ended" "" "$(pgrep -fx "sleep 72")"
rm "$HOME/claude"
check "without Claude Code there is no answer" "" "$(answer 2>/dev/null)"
check "nor without the folder" "" "$(answer "$HOME/gone" 2>/dev/null)"

rm -rf "$HOME"
exit $failed
