# Runs in a sandbox: makes or removes a delivery's worktree in the sandbox's clone.
#
#   sh -c <this> hub-worktree make <clone> <name> <folder>     folder: where in it the session works, or nothing
#   sh -c <this> hub-worktree remove <clone> <name>
#
# It follows the same rules as worktree.rs, which says why. Its only line on stdout is the answer. What git says goes to
# stderr.
#
#   hub made <folder | top>     it is there and whole. `top` when it has no such folder
#   hub gone                    there is nothing left of it
#   hub kept                    it has something that isn't in the default branch
#   hub no-clone                there is no clone of its own here
#   hub half                    the folder isn't a whole worktree
#   hub no-server               the clone has no server, or only the person's checkout
#   hub not-fetched             the server couldn't be asked
#   hub busy                    something else here is still at work with the worktrees
#   hub failed                  anything else
what=$1 root=$2 name=$3 folder=$4
exec 3>&1 >&2
# Only to be called in this shell itself, since it has to end it.
say() {
    echo "hub $*" >&3
    exit
}
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY
# Nobody is there to type a password.
export GIT_TERMINAL_PROMPT=0 LC_ALL=C
# What git starts may go on after it, such as a cache for sign-ins or a hook's. It mustn't have the lock or the answer.
git() { command git -c core.fsmonitor=false "$@" 3>&- 9>&-; }

cd "$root" || say no-clone
# A folder of the person's that is mounted. The hub asks sbx too, which is more certain.
case $(stat -f -c %T .git) in
'' | fuse* | virtiofs | v9fs | 9p | nfs* | cifs | smb*) say no-clone ;;
esac
[ -d .git ] || say no-clone
common=$(git rev-parse --path-format=absolute --git-common-dir) || say failed
[ "$common" = "$(pwd -P)/.git" ] || say no-clone
worktrees=$(pwd -P)/.claude/worktrees
path=$worktrees/$name

# Git has it too while it removes one.
(umask 077 && mkdir -p "$HOME/.hub") && exec 9>>"$HOME/.hub/worktrees.lock" || say failed
flock -w 60 9 || say busy

# Sets `kept` to git's own folder for the worktree, if git has finished making it.
whole() {
    link=$(cat "$path/.git") || return 1
    kept=${link#gitdir: }
    [ "$kept" != "$link" ] || return 1
    case $kept in /*) ;; *) kept=$path/$kept ;; esac
    kept=$(cd "$kept" && pwd -P) || return 1
    [ "${kept%/*}" = "$common/worktrees" ] || return 1
    for file in HEAD commondir index; do [ -f "$kept/$file" ] || return 1; done
    mark=$kept/session-hub-removes
    # Nobody is removing it now, since this has the lock. If nothing was deleted, it is whole.
    [ ! -e "$mark" ] || { changes && [ -z "$changes" ] && rm "$mark"; }
}
changes() { changes=$(git -C "$path" status --porcelain --untracked-files=normal); }

# Sets `newest` to the commit that the default branch is at on the server.
newest() {
    url=$(git config --get remote.origin.url)
    case $? in 0 | 1) ;; *) say failed ;; esac
    # sbx gives the clone this one when the person's checkout has no server.
    case $url in '' | /run/sandbox/source*) say no-server ;; esac
    # The clone's own origin/HEAD is what the person had checked out when the sandbox was made.
    head=$(timeout 30 git ls-remote --symref origin HEAD 3>&- 9>&-) || say not-fetched
    branch=$(echo "$head" | sed -n 's|^ref: refs/heads/\(.*\)	HEAD$|\1|p')
    [ -n "$branch" ] || {
        echo "The server doesn't say which its default branch is."
        say not-fetched
    }
    fetch || case $said in
    # A session may be fetching too.
    *"cannot lock ref"*) sleep 1 && fetch || say not-fetched ;;
    *) say not-fetched ;;
    esac
    newest=$(git rev-parse --verify "$fetched^{commit}") || say failed
}
# To a ref of the hub's own. Among those of origin the clone has the person's branches too, also some that were never on the
# server, and one of those can be in the way of a new one's name.
fetched=refs/session-hub-newest
fetch() {
    said=$(timeout 120 git fetch --quiet --no-auto-maintenance origin "+refs/heads/$branch:$fetched" 2>&1 3>&- 9>&-)
    set -- $?
    echo "$said"
    return "$1"
}

# Git leaves its own lock when it was cut off from making a worktree, also at the very end. Others are someone's.
has_gits_lock() { [ "$(cat "$1/locked" 2>/dev/null)" = initializing ]; }

# Git is about to forget what it has of worktrees with this name. Give commits that no branch has a ref first.
keep_commits() {
    for old in "$common"/worktrees/*; do
        [ -e "$old/gitdir" ] || continue
        its=$(cat "$old/gitdir") || say failed
        its=${its%/.git}
        [ "${its##*/}" = "$name" ] || continue
        # Its history is kept in another way.
        [ ! -e "$old/reftable" ] || say failed
        # Git was cut off while it made it. Forced twice, git makes it again.
        [ ! -e "$old/locked" ] || { [ -e "$old/index" ] && ! has_gits_lock "$old"; } || again=-f
        ids=$(cat "$old/HEAD") || say failed
        if [ -e "$old/logs/HEAD" ]; then
            log=$(cut -d ' ' -f 2 "$old/logs/HEAD") || say failed
            ids="$log $ids"
        fi
        for id in $(echo "$ids" | tr ' ' '\n' | grep -E '^[0-9a-f]{40,}$' | tac | uniq); do
            # One that is lost can't be kept.
            git cat-file -e "$id^{commit}" || continue
            new=$(git rev-list -1 "$id" --not --branches --remotes --tags --glob=refs/session-hub) || say failed
            [ -z "$new" ] || git update-ref "refs/session-hub/$id" "$id" || say failed
        done
    done
}

make() {
    if [ -L "$path" ] || [ -n "$(ls -A "$path" 2>/dev/null)" ]; then
        whole || say half
    else
        newest
        git check-ignore -q .claude/worktrees/x || {
            file=$common/info/exclude
            mkdir -p "$common/info" || say failed
            [ ! -s "$file" ] || [ -z "$(tail -c 1 "$file")" ] || echo >>"$file"
            echo /.claude/worktrees/ >>"$file" || say failed
        }
        again=
        keep_commits
        # shellcheck disable=SC2086
        git worktree add -f $again --detach "$path" "$newest" || say failed
    fi
    [ -z "$folder" ] || [ -d "$path/$folder" ] || say made top
    say made folder
}

remove() {
    [ -e "$path" ] || [ -L "$path" ] || say gone
    whole || say half
    changes || say failed
    [ -z "$changes" ] || say kept
    # Git would delete another worktree inside this one along with it.
    all=$(git worktree list --porcelain) || say failed
    while IFS= read -r other; do
        case $other in "worktree $path/"*) [ ! -e "${other#worktree }" ] || say kept ;; esac
    done <<A
$all
A
    newest
    tree=$(git rev-parse --verify "$newest^{tree}") || say failed
    # Merging it would change nothing. This holds for a squash merge too.
    merged=$(git -C "$path" merge-tree --write-tree "$newest" HEAD) || say kept
    [ "$merged" = "$tree" ] || say kept
    ! has_gits_lock "$kept" || git worktree unlock "$path" || say failed
    # The fetch may have taken a while.
    changes || say failed
    [ -z "$changes" ] || say kept
    : >"$mark" || say failed
    # Without --force, git refuses if something has changed since.
    command git -c core.fsmonitor=false worktree remove "$path" 3>&- && say gone
    # Git refused, unless a file is missing. Without its own `.git`, this would be the status of the clone.
    [ -f "$path/.git" ] && changes && ! echo "$changes" | grep -q '^ D' && rm "$mark"
    say failed
}

case $what in
make) make ;;
remove) remove ;;
esac
