#!/usr/bin/env bash
set -euo pipefail

if [ $# -ne 1 ]; then
    echo "Usage: $0 DIR" >&2
    exit 1
fi

DIR="$1"
REMOTE="${DIR}.origin.git"

rm -rf "$DIR" "$REMOTE"
mkdir -p "$DIR"

export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME="Mina Solberg"
export GIT_AUTHOR_EMAIL="mina@example.invalid"
export GIT_COMMITTER_NAME="Mina Solberg"
export GIT_COMMITTER_EMAIL="mina@example.invalid"

TICK=1735689600 # 2025-01-01T00:00:00Z
commit() {
    local msg="$1"
    TICK=$((TICK + 3600))
    GIT_AUTHOR_DATE="${TICK} +0000" GIT_COMMITTER_DATE="${TICK} +0000" \
        git commit -q -m "$msg"
}

git init -q --bare "$REMOTE"
git init -q -b main "$DIR"
cd "$DIR"
git remote add origin "$REMOTE"

# Initial files and base history (12 commits on main).
cat > README.md <<'EOF'
# Kestrel

A small sample repository for testing Oxel's local git screens.
EOF
cat > config.toml <<'EOF'
name = "kestrel"
port = 8080
workers = 4
EOF
cat > old_name.txt <<'EOF'
This file will later be renamed in the working tree.
Line two of the file.
EOF
cat > shared.txt <<'EOF'
header = "kestrel"
mode = "standard"
retries = 3
footer = "end"
EOF
mkdir -p assets
if git lfs version >/dev/null 2>&1; then
    git lfs install --local >/dev/null
    git lfs track '*.bin' >/dev/null
    printf 'Kestrel flight data\r\n' > 'assets/Flügel [final] 01.bin'
else
    printf '%s\n' '*.bin filter=lfs diff=lfs merge=lfs -text' > .gitattributes
    printf 'version https://git-lfs.github.com/spec/v1\noid sha256:%064d\nsize 21\n' 1 > 'assets/Flügel [final] 01.bin'
fi
git add -A
commit "Initial commit: scaffold kestrel project"

for i in $(seq 2 12); do
    printf 'step %d\n' "$i" >> changelog.txt
    git add changelog.txt
    commit "Record milestone $i in changelog"
done

# Tag v0.1.0 (lightweight).
git tag v0.1.0

# Create a feature branch with 5 commits and merge it into main.
git switch -q -c feature/index
for i in $(seq 1 5); do
    printf 'pub fn index_%d() -> usize { %d }\n' "$i" "$i" >> index.rs
    git add index.rs
    commit "Add index helper $i"
done
git switch -q main
TICK=$((TICK + 3600))
GIT_AUTHOR_DATE="${TICK} +0000" GIT_COMMITTER_DATE="${TICK} +0000" \
    git merge -q --no-ff feature/index -m "Merge branch 'feature/index'"

# Create another feature branch with 4 commits and merge it into main.
git switch -q -c feature/metrics
for i in $(seq 1 4); do
    printf 'metric_%d = %d\n' "$i" "$((i * 10))" >> metrics.txt
    git add metrics.txt
    commit "Track metric $i"
done
git switch -q main
TICK=$((TICK + 3600))
GIT_AUTHOR_DATE="${TICK} +0000" GIT_COMMITTER_DATE="${TICK} +0000" \
    git merge -q --no-ff feature/metrics -m "Merge branch 'feature/metrics'"

# Annotated tag v0.2.0.
TICK=$((TICK + 3600))
GIT_AUTHOR_DATE="${TICK} +0000" GIT_COMMITTER_DATE="${TICK} +0000" \
    git tag -a v0.2.0 -m "Release v0.2.0 with index and metrics"

# Push main and tags to bare origin.
git push -q -u origin main
git push -q origin --tags

# Create branch ahead of origin.
git switch -q -c feature/ahead
for i in $(seq 1 3); do
    printf 'ahead %d\n' "$i" >> ahead.txt
    git add ahead.txt
    commit "Work ahead of origin ($i)"
done
git push -q -u origin feature/ahead
printf 'local only 1\n' >> ahead.txt
git add ahead.txt
commit "Local commit ahead of origin/feature/ahead (1)"
printf 'local only 2\n' >> ahead.txt
git add ahead.txt
commit "Local commit ahead of origin/feature/ahead (2)"

# Create branch behind origin (push 2 commits, then reset local back 2).
git switch -q -c feature/behind main
printf 'behind 1\n' >> behind.txt
git add behind.txt
commit "Remote commit 1 on feature/behind"
printf 'behind 2\n' >> behind.txt
git add behind.txt
commit "Remote commit 2 on feature/behind"
git push -q -u origin feature/behind
git reset -q --hard HEAD~2

# Create a branch that will conflict with main on shared.txt.
git switch -q -c feature/conflict main
cat > shared.txt <<'EOF'
header = "kestrel"
mode = "fast-path"
retries = 5
footer = "end"
EOF
git add shared.txt
commit "Switch shared config to fast-path"

# Advance main with 3 more commits (including a conflicting edit to shared.txt) so main is ahead of origin.
git switch -q main
cat > shared.txt <<'EOF'
header = "kestrel"
mode = "safe-mode"
retries = 1
footer = "end"
EOF
git add shared.txt
commit "Switch shared config to safe-mode"

printf 'extra note 1\n' >> notes_log.txt
git add notes_log.txt
commit "Add operational notes"

printf 'extra note 2\n' >> notes_log.txt
git add notes_log.txt
commit "Expand operational notes"

# Create a stash with a message and untracked file.
printf 'stash experiment\n' >> README.md
printf 'scratch data\n' > scratch_stash.txt
git stash push -q -u -m "WIP: experimental cache"

# Trigger a merge conflict on shared.txt, then also leave staged, unstaged, untracked, and renamed changes.
git merge -q feature/conflict || true

# Staged new file.
printf 'staged content line 1\nstaged content line 2\n' > staged.txt
git add staged.txt

# Renamed file (staged).
git mv old_name.txt renamed_file.txt

# Unstaged modification to tracked file.
printf '\nLocal unstaged edit in README.\n' >> README.md

# Untracked file.
printf 'Untracked scratch notes.\n' > untracked.txt

echo "Demo repository ready at: $DIR"
echo "Bare remote at: $REMOTE"
echo "Run with: OXEL_LOCAL=\"$DIR\" cargo run -p oxel"
