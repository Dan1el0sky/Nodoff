# test-times

How long each end-to-end test of Nodoff took on GitHub, one "seconds name" line each, in
`e2e-times.txt`. The tests are shared out between 8 machines by these times, so that the machines
finish together.

- GitHub writes this branch after the tests of a pull request or release. Do not edit it by hand:
  the next save replaces whatever is here.
- It holds no code and is never merged.
- Without it the tests still run, shared out by `tests/e2e-times.txt` in the code, and the next save
  creates it again.

How it works: `DOCUMENTATION.md` on `main`, section "Releasing".
