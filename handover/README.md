# Hand-over: a `near` promise beside a late ring (pull request 2, eighth review)

The fix is unfinished. Its code is on the branch `handover/near-late-ring`, commit `9fc4579`; this branch holds only
the material around it.

- `DESIGN.md`: the rules of the third design, what it gives up, what was checked and what was not.
- `review-round2/FINDINGS.md`: what blocked the second design (`5d7b7f7`), and which histories show each fault.
- `harness/`: replays a history through the real store under a set clock.
- `histories/`: every history replayed, one JSON line each, gzipped.
- `results/<version>/`: what each version rang. `main` was built at `94fb6d6`; `rules.rs`
  and `store/schedules.rs` are the same up to `12c946c`. `bcd8568` is the pull request's head; `round2` is `5d7b7f7`; `round3` is `9fc4579`.
- `compare.py`: counts the differences between them. `COUNTS.txt` is its output.
- `generators/`: made the random sets.

All data is invented. Times are Seoul's, in January and February 2090.

## Commits on the code branch

`git log --first-parent bcd8568..9fc4579`. Everything up to `5d7b7f7` is rounds one and two. Round three is two commits:
`ae903ed` (code and six tests) and `9fc4579` (`docs/design.md`).

## Running a history

1. Check out the version to test in a directory of its own. The harness changes its source: never commit from it.
2. `python3 harness/hooks.py <checkout> n` puts the clock and the recorder in and installs the test. Use `n` for sets
   whose lines hold `promises`, `w` for sets whose lines hold `schedule`. `COUNTS.txt` names the harness of each set.
   Under the wrong one every shard panics and the results are empty.
3. Unpack a set, then in the checkout:
   `SHARDS=8 HISTORIES=/abs/rc_c5.jsonl OUT=/abs/out/rc_c5 cargo test --test main -- --nocapture replays`
4. Each shard writes `/abs/out/rc_c5.<shard>`. `python3 harness/show.py rc_c5 7 19` prints what all stored versions rang
   for histories 7 and 19; add `--out /abs/out` to print a run of your own beside them.

`hooks.py` was run on `9fc4579` alone. `main` also needed the signals' names carried into each ring, which
`hooks.py --main` does; that is how `94fb6d6` was built. It has not been tried on a newer `main`.

A ring in a result is `[turn, clock when rung, signals, rules, promise, cursor before]`, times in epoch milliseconds.
