# What blocked the second design (`5d7b7f7`)

Two readers read it apart from each other, and both blocked it. Days are of January 2090. Line numbers are of `5d7b7f7`.

## Worse than both `main` and `bcd8568`

1. **Q2 rings beside a turn Q1 never rang.** `rc_c5` 19, 7, 11, 23, 5, 17.
   P: each signal + 2 h, and Fri 6 09:00. Q1: near P − 1 h, `count` 2, and Thu 12 10:00. Q2: near Q1 + 10 min. A signal
   of Fri 08:00 is told at 12:00; others come in time on Sun 8 09:00 and Tue 10 09:00.
   Q2 rings "Sun 8 10:10" on Thu 12, though Q1 never rang Sun 10:00.
   Cause: `rules.rs` 600-658, `beside`. A turn that rang before P's late ring went to `places.spare`, and `settle` took
   its place back too late.
2. **One ring spends two places of a `count`,** so a turn both others ring is lost. `rc_c3` 8, 2, 15, 11; `rc_c2` 4, 8.
   P: each signal + 1 h, and Thu 5 12:00, Fri 6 09:00. Q: near P + 24 h, `count` 2, `except` Saturday. One signal is
   told in time on Thu 10:00, another of the same moment on Fri 09:30. Q rings Fri 11:00 only; both others ring 12:00
   as well.
   Cause: `rules.rs` about 470 and 600-645. Equal turns were never made one.

Both came from giving places in the order of the turns' own times.

## `main` rings, `5d7b7f7` does not

Set-up for 3 to 5: P is each signal + 1 h, and Fri 6 09:00. Q is near P + 24 h, `except` Saturday. A signal of Thu 5
10:00 is told on Fri 09:30, so Q's turn is Fri 11:00.

3. **A moved turn is lost when an unrelated rule of Q is edited** after the turn's own time. `rc_c1` 8; `rc_c2` 47, 48.
   Move Fri 11:00 to Mon 9 10:00, add a clock rule on Sat 12:00: Monday is silent.
   Cause: `schedules.rs` 1023 and 1051 dropped the kept turns when any rule differed.
4. **An unrelated rule added to P silences Q.** Add a clock rule to P on Fri 10:30: Q's Fri 11:00 never rings.
   Cause: P's late ring went with its old rules.
5. **A turn moved past the seven days signals are kept never rings.** Move Fri 11:00 to Tue 17: silent once the signal
   is pruned. `main` and `bcd8568` do this too, but `docs/design.md` said otherwise.

## Code no test held

One-line mutations that left every test green: `rules.rs` 478 (`again` always false), 609 and 640; `schedules.rs` 455
and 460.

## The tests that show each again

In `tests/waker.rs` on the code branch. The first five fail on `5d7b7f7` and pass on `9fc4579`.

- 1: `a_promise_near_a_counted_one_beside_a_late_ring_rings_only_when_that_one_did`
- 2: `a_late_ring_takes_one_place_of_a_count_whatever_turns_stand_beside_it`
- 3: `a_turn_beside_a_late_ring_outlives_a_rule_added_to_its_promise`
- 4: `a_turn_beside_a_late_ring_outlives_a_rule_added_to_the_other_promise`
- 5: `a_turn_beside_a_late_ring_moved_past_the_days_its_signal_is_kept_rings`
- The untested code: `a_turn_beside_a_late_ring_moved_onto_a_turn_of_its_own_or_moved_twice_rings_once_each_time`
