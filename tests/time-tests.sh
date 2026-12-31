#!/usr/bin/env bash
# Passes on what `cargo test -- --test-threads=1` prints, and writes "seconds name" for each test that
# passed to the file given. One test runs at a time, so its time is the gap since the line that ended
# the one before it. Used by .github/workflows/build.yml.
out=$1
: > "$out"
# In microseconds, whatever the decimal separator is.
now() { echo "${EPOCHREALTIME//[!0-9]/}"; }
last=$(now)
name=
while IFS= read -r line || [ -n "$line" ]; do
  printf '%s\n' "$line"
  line=${line%$'\r'}
  # "test x ... ok" is one line, unless something was printed in between, as the warning about a slow
  # test is: the "ok" then comes on a line of its own.
  if [[ $line =~ ^test\ ([^ ]+)\ \.\.\.\ (.*)$ ]]; then
    name=${BASH_REMATCH[1]}
    line=${BASH_REMATCH[2]}
  fi
  if [ -n "$name" ] && [[ $line =~ ^(ok|FAILED)$ ]]; then
    at=$(now)
    # A failed test may have stopped early or waited out a time limit: its time says nothing.
    [ "$line" = ok ] && echo "$(((at - last + 500000) / 1000000)) $name" >> "$out"
    last=$at
    name=
  elif [[ $line =~ ^running\ [0-9]+\ tests?$ ]]; then
    last=$(now)
  fi
done
