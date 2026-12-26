# The third design

P is the promise a signal rings, Q is `near` P, L is `near` Q. A *signal turn* is Q's turn counted from the moment the
signal happened; an *ordinary turn* is counted from the moment P rang.

## The rules

1. Where P rings late, Q counts from that ring, as at `bcd8568`. Where `except` drops that turn, or it is past the
   rule's `until`, Q takes the signal turn instead, if it is still ahead of the last turn read.
2. Q's row keeps, for each late ring of P, the turns it gave and when they rang. The key is **the moment P rang**, not
   the signal's turn. An entry goes once P no longer shows that ring and 40 days have passed.
3. **One ring of P takes one place of Q's `count`**, however many turns it gave. Two turns of one moment are one turn.
   Round two gave places in the order of the turns' own times; that rule is gone, and `Places`, `settle` and `spare`
   with it.
4. An ordinary turn that has a place always rings. Checking `count` once more there lost 158 turns that only `bcd8568`
   rings, against 103 without the check.
5. An edit of Q's rules hands the kept turns on for each rule whose `near` and zone did not change.
6. When P's rules change, a signal turn stays only if it is still ahead and P still gives it. Keeping past ones made a
   ring 27 hours late. A turn moved by hand stays without this condition.
7. No migration: the field is optional and `bcd8568` ignores it.

Where it is: `src/schedule/mod.rs` (`GivenTurns`, `LateRing.added`, `Context::own_turns`), `src/schedule/rules.rs`
(`beside_late`, `beside`, `near_late`), `src/store/schedules.rs` (`given_now`, `reckon`).

## Where it rings less

Every number that `compare.py` counts stands in `COUNTS.txt`, with the histories behind it. It counts 55,529 histories
with `near` promises. The causes named here were read by hand.

**Worse than `bcd8568`: two signals and four promises.** The aim was none.

- Two signals are lost: `s1` 91002027 and `rx` 9081003878. A near turn `bcd8568` lost now rings and moves the reading
  past an earlier turn of another signal. Closing and reopening the promise then drops that signal. `main` and round
  two do not ring it either. We found no way round it.
- `ed` 9091002372 and `rc_r1` 9075002201: the new near turn moves the reading past a turn that `shift: before` had
  pulled forward.
- `g1` 1002721 and `ed` 9091001015: a ring of P that Q read past unrung still took a place of `count`.

27 near promises ring fewer times than at `bcd8568`. The other 23 follow from the rules above: a repeat is gone, P never
rang that turn, a moved turn stands in for it, or `bcd8568` had rung more than `count`.

**44 turns that `main` and `bcd8568` both ring are absent,** 41 of them near turns. For 35 the same signal rings at
another moment. For 3 `count` is full, for 3 P rings at another moment, and for 3 the same ring gives another turn.

**1,203 of 60,359 near promises ring fewer times than on `main`** (`bcd8568`: 5,319; round two: 1,144), leaving out
4,181 histories in which some version refused a step. The smallest is `s1` 91003496. P is a signal + 1 h with `shift: before`, Q is P + 5 h, `except` Saturday. The signal of Friday 17:34 is
told at 23:39. Q rings once, for 23:34. `main` rings it for 05:39 as well.

102 of these promises did not ring less than `main` in round two, and 25 of them have no `count` of their own.
`COUNTS.txt` lists them. **Nobody has read them one by one.**

In `b2` (harness `w`), 42000411, 42001867 and 42002427 ring one near turn fewer than round two and `bcd8568`. In the
first two, which we read, P's late ring had already given Q its signal turn, and `main` does not ring the missing turn
either. The third is unread. The other 38,170 histories of that harness ring exactly as in round two.

## Where it may ring more

- L may ring once more than its `count` in a chain of three. `h5` 9: `count` 1, rings Friday 12:00 and Monday 10:00.
  53 of 3,895 counted rules go over with this design alone.
- 1,594 near turns ring that neither `main` nor `bcd8568` rings. 1,118 of them are signal turns round two has too.
- No turn rang twice for one moment.

## Speed

A chain of three with 60 late signals takes 55 s in a debug build (`main` 60 s). One with 150 did not finish, here or in
round two; `bcd8568` takes 18 s. That history is left out of `deep`'s results.

## Checked

- The whole suite (546 tests), clippy and fmt pass on `9fc4579`, built beside the public `app-sdk` `252f1f5` and `chat`
  `cecadb1`. The quick check, personal data included, passes with `plugged` taken out of `testbed.toml`, since our
  testbed does not know that key.
- Five of the six new tests fail on `5d7b7f7`. The sixth guards code no test held before. Four one-line mutations of the
  new code are each caught.

## Not done

- **No verifier and no independent reader has seen `9fc4579`.** Independent readers blocked both earlier rounds after
  their suites had passed.
- The 102 promises above.
- Ten older sets without a `near` promise were not rerun on `9fc4579`, so they are not here.
- `plugged`.
- The text of the pull request still describes `bcd8568`.
