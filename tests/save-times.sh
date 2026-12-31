#!/usr/bin/env bash
# Puts the test times of a run on the branch test-times, which holds only that file and a README,
# both written here. Takes the folder with the "seconds name" files of the run. A test the run did not time keeps the time it had.
# Used by .github/workflows/save-times.yml.
set -euo pipefail

measured=$(cat "$1"/*.txt 2>/dev/null || true)
if [ -z "$measured" ]; then
  echo "no test was timed"
  exit 0
fi

export GIT_AUTHOR_NAME="github-actions[bot]"
export GIT_AUTHOR_EMAIL="41898282+github-actions[bot]@users.noreply.github.com"
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL

readme='# test-times

How long each end-to-end test of Nodoff took on GitHub, one "seconds name" line each, in
`e2e-times.txt`. The tests are shared out between 8 machines by these times, so that the machines
finish together.

- GitHub writes this branch after the tests of a pull request or release. Do not edit it by hand:
  the next save replaces whatever is here.
- It holds no code and is never merged.
- Without it the tests still run, shared out by `tests/e2e-times.txt` in the code, and the next save
  creates it again.

How it works: `DOCUMENTATION.md` on `main`, section "Releasing".'

# Another run may save at the same moment: the push is then refused, and it starts over.
for attempt in 1 2 3 4 5; do
  parent= old=
  if git fetch -q --depth 1 origin test-times; then
    parent=$(git rev-parse FETCH_HEAD)
    old=$(git show FETCH_HEAD:e2e-times.txt)
  fi
  # A later line for a test wins. Longest first.
  new=$(printf '%s\n%s\n' "$old" "$measured" |
    awk '!/^#/ && NF == 2 { seconds[$2] = $1 } END { for (name in seconds) print seconds[name], name }' |
    LC_ALL=C sort -k1,1nr -k2,2)
  blob=$(printf '%s\n%s\n' "# Seconds each end-to-end test last took on GitHub. Written by GitHub after each run." "$new" |
    git hash-object -w --stdin)
  about=$(printf '%s\n' "$readme" | git hash-object -w --stdin)
  tree=$(printf '100644 blob %s\tREADME.md\n100644 blob %s\te2e-times.txt\n' "$about" "$blob" | git mktree)
  if [ -n "$parent" ] && [ "$tree" = "$(git rev-parse "$parent^{tree}")" ]; then
    echo "the times have not changed"
    exit 0
  fi
  commit=$(git commit-tree "$tree" ${parent:+-p "$parent"} -m "Test times from run ${GITHUB_RUN_ID:-by hand}")
  if git push -q origin "$commit:refs/heads/test-times"; then
    echo "saved the times of $(wc -l <<< "$measured") tests"
    exit 0
  fi
  sleep "$attempt"
done
echo "::error::could not save the test times"
exit 1
