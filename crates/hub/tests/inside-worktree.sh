#!/bin/sh
# Tests of `worktree.sh`, which runs in a sandbox, with a clone and a server in a folder of their own. They need Linux and
# git, and neither a sandbox nor a sign-in:
#
#   sh crates/hub/tests/inside-worktree.sh
worktree=$(cat "$(dirname "$0")/../src/inside/worktree.sh") || exit 1
HOME=$(mktemp -d)
export HOME
# Where this was run from may be a worktree of Windows', which git here can't read.
cd "$HOME" || exit 1
failed=0

check() { # <what> <expected> <got>
    if [ "$2" = "$3" ]; then
        echo "ok      $1"
    else
        printf 'FAILED  %s\n  expected: %s\n  got:      %s\n' "$1" "$2" "$3"
        failed=1
    fi
}

git config --global user.name t
git config --global user.email t@example.com
git config --global init.defaultBranch trunk
server=$HOME/server clone="$HOME/min klon"
all=$clone/.claude/worktrees
git init -q "$server"
commit() { # <folder> <file> <text>
    mkdir -p "$(dirname "$1/$2")"
    printf '%s\n' "$3" >"$1/$2"
    git -C "$1" add -A && git -C "$1" commit -q -m "$2"
}
commit "$server" a.txt one
commit "$server" sub/b.txt b
# As sbx makes it: what the person had checked out looks like the server's default branch.
git -C "$server" switch -q -c the-persons
git clone -q "$server" "$clone"
git -C "$server" switch -q trunk
git -C "$server" branch -q -D the-persons
ask() { sh -c "$worktree" hub-worktree "$@" 2>"$HOME/said"; }
make() { ask make "$clone" "$1" "$2"; }
remove() { ask remove "$clone" "$1"; }
there() { [ -e "$all/$1" ] && echo yes; }

commit "$server" new.txt new
check "a worktree is made" "hub made folder" "$(make 'räkna-1' sub)"
check "on the newest of the server's default branch" "$(git -C "$server" rev-parse trunk)" "$(git -C "$all/räkna-1" rev-parse HEAD)"
check "without a branch" "" "$(git -C "$all/räkna-1" branch --show-current)"
check "and the clone doesn't list it" "" "$(git -C "$clone" status --porcelain)"
check "a folder that isn't in it is told of" "hub made top" "$(make 'räkna-1' not/there)"
check "without a folder it is the top" "hub made folder" "$(make 'räkna-1' '')"
git -C "$clone" remote set-url origin "$HOME/gone"
check "one that is there needs no server" "hub made folder" "$(make 'räkna-1' sub)"
check "a new one does" "hub not-fetched" "$(make two '')"
check "and nor is one removed without" "hub not-fetched" "$(remove 'räkna-1')"
git -C "$clone" remote set-url origin /run/sandbox/source
check "the person's checkout is no server" "hub no-server" "$(make two '')"
git -C "$clone" remote remove origin
check "nor is none" "hub no-server" "$(make two '')"
git -C "$clone" remote add origin "$server"
check "nothing was made of these" "" "$(there two)"

# Only the clone has the one without more in its name.
git -C "$clone" update-ref refs/remotes/origin/topic HEAD
git -C "$server" branch topic/more
check "a branch of the person's isn't in the way of the server's" "hub made folder" "$(make topic '')"

{ echo '#!/bin/sh'; echo 'sleep 66 >/dev/null 2>&1 </dev/null &'; echo 'exec git-upload-pack "$@"'; } >"$HOME/serves"
chmod +x "$HOME/serves"
git -C "$clone" config remote.origin.uploadpack "$HOME/serves"
check "a server is asked by something that goes on" "hub made folder" "$(make helper '')"
check "which is still there" yes "$(pgrep -fx 'sleep 66' >/dev/null && echo yes)"
check "and doesn't have the lock" free "$(flock -n "$HOME/.hub/worktrees.lock" echo free)"
pkill -fx 'sleep 66'
git -C "$clone" config --unset remote.origin.uploadpack

one=$all/räkna-1
echo x >"$one/untracked.txt"
check "what isn't committed keeps it" "hub kept" "$(remove 'räkna-1')"
rm "$one/untracked.txt"
git -C "$one" switch -q -c feature
commit "$one" a.txt two
commit "$one" c.txt c
check "so does what isn't merged" "hub kept" "$(remove 'räkna-1')"
git -C "$one" push -q origin feature
check "also when it is pushed" "hub kept" "$(remove 'räkna-1')"
git -C "$server" merge -q --squash feature >/dev/null
git -C "$server" commit -q -m squashed
commit "$server" later.txt later
git -C "$clone" worktree add -q --detach "$one/inner" 2>/dev/null
echo /inner/ >>"$clone/.git/info/exclude"
check "another worktree inside it keeps it" "hub kept" "$(remove 'räkna-1')"
git -C "$clone" worktree remove "$one/inner"
git -C "$clone" worktree lock "$one"
check "one that is locked is left" "hub failed" "$(remove 'räkna-1')"
check "and is still whole" "hub made folder" "$(make 'räkna-1' '')"
git -C "$clone" worktree unlock "$one"
check "it is removed when it is merged, also as one commit" "hub gone" "$(remove 'räkna-1')"
check "for certain" "" "$(there 'räkna-1')"
check "a second time there is nothing to do" "hub gone" "$(remove 'räkna-1')"
check "and it can be made again" "hub made folder" "$(make 'räkna-1' sub)"

make lost '' >/dev/null
git -C "$clone" worktree add -q --detach "$HOME/the-persons" 2>/dev/null
rm -rf "$HOME/the-persons"
commit "$all/lost" first.txt 1
commit "$all/lost" second.txt 2
work=$(git -C "$all/lost" rev-parse HEAD)
git -C "$all/lost" switch -q --detach trunk 2>/dev/null || git -C "$all/lost" switch -q --detach origin/trunk
rm -rf "$all/lost"
check "one whose folder is gone is made again" "hub made folder" "$(make lost '')"
check "and its commits get a ref" "$work" "$(git -C "$clone" for-each-ref --format='%(objectname)' refs/session-hub)"
check "git doesn't forget another whose folder is gone" 1 "$(git -C "$clone" worktree list | grep -c "^$HOME/the-persons ")"

mark=$clone/.git/worktrees/lost/session-hub-removes
: >"$mark"
check "a removal that never began is forgotten" "hub made folder" "$(make lost '')"
check "with its mark" "" "$(ls "$mark" 2>/dev/null)"
: >"$mark"
rm "$all/lost/a.txt"
check "one that was cut off leaves half a worktree" "hub half" "$(make lost '')"
check "which isn't removed" "hub half" "$(remove lost)"
rm "$mark"
check "a file that the session deleted doesn't" "hub made folder" "$(make lost '')"
echo work >"$all/lost/work.txt"
rm "$all/lost/.git"
check "without its .git it isn't used" "hub half" "$(make lost '')"
check "nor removed" "hub half" "$(remove lost)"
check "and what is in it stays" work "$(cat "$all/lost/work.txt")"
mkdir -p "$all/other" && echo x >"$all/other/x"
check "nor is a folder of something else" "hub half" "$(make other '')"
ln -s "$server" "$all/link"
check "nor a link" "hub half" "$(make link '')"

make cut '' >/dev/null
rm -rf "$all/cut" "$clone/.git/worktrees/cut/index"
echo initializing >"$clone/.git/worktrees/cut/locked"
check "one that git was cut off from making is made again" "hub made folder" "$(make cut '')"
commit "$all/cut" cut.txt cut
work=$(git -C "$all/cut" rev-parse HEAD)
rm -rf "$all/cut"
echo initializing >"$clone/.git/worktrees/cut/locked"
check "also when it was cut off at the very end" "hub made folder" "$(make cut '')"
check "and what was committed there gets a ref" "$work" "$(git -C "$clone" rev-parse "refs/session-hub/$work")"
rm -rf "$all/cut"
echo "on a drive" >"$clone/.git/worktrees/cut/locked"
check "but one that someone has locked isn't" "hub failed" "$(make cut '')"
rm "$clone/.git/worktrees/cut/locked"

flock "$HOME/.hub/worktrees.lock" sleep 1 &
sleep 0.2
check "it waits for its turn" "hub made folder" "$(make cut '')"
check "a folder that isn't there is no clone" "hub no-clone" "$(ask make "$HOME/nowhere" x '')"
check "nor one inside a clone" "hub no-clone" "$(ask make "$clone/sub" x '')"
check "nor a worktree of one" "hub no-clone" "$(ask make "$all/cut" x '')"
echo '[bad' >>"$clone/.git/config"
check "a clone that git can't read is told of" "hub failed" "$(make bad '')"
check "with what git says" yes "$(grep -q 'bad config' "$HOME/said" && echo yes)"

rm -rf "$HOME"
exit $failed
