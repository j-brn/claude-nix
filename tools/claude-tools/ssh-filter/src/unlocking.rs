//! The state that the key listings of all connections share while they wait for an unlocked agent.

use std::time::Duration;

use host_prompt::{Snapshot, Unlocking as Outcome};

// Less is too little to read the screen and type the password; a shorter wait gives half its time.
const LEAST_LEFT: Duration = Duration::from_secs(15);
// Long enough for an unlock program that still runs to finish, and for the user to turn to a
// session whose screens come and go. A short timeout gives a quarter, so that a wait outlasts it.
const HOLD: Duration = Duration::from_secs(30);
// One caller that leaves is a command that was stopped. A second one in a row may be a session that
// leaves on purpose, before the user can deny.
const LEFT_BEFORE_HOLD: u32 = 2;

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Waiting(Wait),
    GaveUp,
}

struct Wait {
    // It tells a wait from every other one, since a later wait has a later deadline.
    deadline: Duration,
    callers: usize,
    // Whether the vault was unlocked during the wait.
    opened: bool,
    // The last time at which a screen may start.
    latest: Duration,
}

/// What the listings of all connections share about the unlock.
#[derive(Default)]
pub(crate) struct Unlocking {
    state: State,
    // The deadline of the wait whose unlock screen is up. The screen can outlive that wait, while
    // somebody types.
    screen: Option<Duration>,
    // The deadline of the last wait that ended. Its callers may see that only after the next wait
    // began.
    ended: Duration,
    // How many screens in a row lost all their callers.
    left: u32,
    // No screen starts before.
    held_until: Duration,
    // Taken before the last listing that showed an empty agent, until keys are seen.
    empty: Option<Snapshot>,
}

impl Unlocking {
    /// The deadline of the wait that a listing without keys joins, and whether that began the wait.
    /// `None` after a wait that ran out of time.
    pub(crate) fn join(&mut self, now: Duration, timeout: Duration) -> Option<(Duration, bool)> {
        match &mut self.state {
            State::GaveUp => None,
            // An expired wait that still has callers is joined too, and `wait` ends it at once.
            State::Waiting(wait) if now < wait.deadline || wait.callers > 0 => {
                wait.callers += 1;

                Some((wait.deadline, false))
            }
            // A wait that all its callers left is still there after its deadline.
            State::Idle | State::Waiting(_) => {
                let deadline = now + timeout;

                self.state = State::Waiting(Wait {
                    deadline,
                    callers: 1,
                    opened: false,
                    latest: deadline - LEAST_LEFT.min(timeout / 2),
                });

                Some((deadline, true))
            }
        }
    }

    /// Takes a caller off the wait until `deadline`, unless it is over.
    pub(crate) fn leave(&mut self, deadline: Duration) {
        if let Some(wait) = self.wait(deadline) {
            wait.callers -= 1;
        }
    }

    /// Whether the wait still runs. One that all its callers left ends here, so that the next
    /// listing gets a deadline of its own.
    pub(crate) fn goes_on(&mut self, deadline: Duration, now: Duration) -> bool {
        let Some(wait) = self.wait(deadline) else {
            return false;
        };

        if wait.callers > 0 {
            return now < deadline;
        }

        self.end(deadline);
        self.left += u32::from(self.screen == Some(deadline));

        false
    }

    /// Records that the vault was unlocked during the wait.
    pub(crate) fn open(&mut self, deadline: Duration) {
        self.left = 0;

        if let Some(wait) = self.wait(deadline) {
            wait.opened = true;
        }
    }

    /// Whether the vault was unlocked during the wait, which still runs.
    pub(crate) fn is_opened(&self, deadline: Duration) -> bool {
        matches!(&self.state, State::Waiting(wait) if wait.deadline == deadline && wait.opened)
    }

    /// Whether a screen of the wait may start now, which then counts as up. One step, so that keys
    /// seen before it end the wait without a screen, and those seen later wait for the screen.
    pub(crate) fn begin_screen(&mut self, deadline: Duration, now: Duration) -> bool {
        let begins = self.goes_on(deadline, now)
            && self.screen.is_none()
            && now >= self.held_until
            && self.wait(deadline).is_some_and(|wait| now <= wait.latest);

        if begins {
            self.screen = Some(deadline);
        }

        begins
    }

    /// Records that the screen is gone, after `outcome`, and holds the next one back when the unlock
    /// program may still run or the callers of several screens left. `timeout` is that of a wait.
    pub(crate) fn end_screen(
        &mut self,
        outcome: Option<Outcome>,
        now: Duration,
        timeout: Duration,
    ) {
        let held_until = now + HOLD.min(timeout / 4);

        self.screen = None;

        match outcome {
            Some(Outcome::Unlocked | Outcome::Denied) => self.left = 0,
            Some(Outcome::Started) => self.held_until = held_until,
            Some(Outcome::Ended) if self.left >= LEFT_BEFORE_HOLD => self.held_until = held_until,
            Some(Outcome::Ended | Outcome::Refused) | None => {}
        }
    }

    /// Whether an unlock screen is up, of this wait or an earlier one.
    pub(crate) fn has_screen(&self) -> bool {
        self.screen.is_some()
    }

    /// Whether the wait has ended, also when the next one runs by now.
    pub(crate) fn is_over(&self, deadline: Duration) -> bool {
        deadline <= self.ended
    }

    /// Ends the wait for all its callers. Whether it was not over yet.
    pub(crate) fn end(&mut self, deadline: Duration) -> bool {
        let runs = self.wait(deadline).is_some();

        if runs {
            self.state = State::Idle;
            self.ended = deadline;
        }

        runs
    }

    /// Ends the wait like [`Unlocking::end`], and lets no other begin until keys are seen.
    pub(crate) fn give_up(&mut self, deadline: Duration) -> bool {
        let runs = self.end(deadline);

        if runs {
            self.state = State::GaveUp;
        }

        runs
    }

    /// Ends whatever wait there is, since the agent holds keys.
    pub(crate) fn keys_seen(&mut self) {
        self.left = 0;

        match &self.state {
            State::Waiting(wait) => {
                self.end(wait.deadline);
            }
            State::Idle | State::GaveUp => self.state = State::Idle,
        }
    }

    /// Keeps what was taken before a listing that showed an empty agent.
    pub(crate) fn listed_empty(&mut self, before: Option<Snapshot>) {
        self.empty = before;
    }

    /// What [`Unlocking::listed_empty`] kept, once, since the agent holds keys now.
    pub(crate) fn take_empty(&mut self) -> Option<Snapshot> {
        self.empty.take()
    }

    fn wait(&mut self, deadline: Duration) -> Option<&mut Wait> {
        match &mut self.state {
            State::Waiting(wait) if wait.deadline == deadline => Some(wait),
            State::Idle | State::Waiting(_) | State::GaveUp => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Duration = Duration::from_secs(1000);
    const TIMEOUT: Duration = Duration::from_secs(120);
    const SECOND: Duration = Duration::from_secs(1);

    fn begin(unlocking: &mut Unlocking, now: Duration) -> Duration {
        let (deadline, begins) = unlocking.join(now, TIMEOUT).unwrap();

        assert!(begins);

        deadline
    }

    // A wait from `now` whose screen came and went when its only caller left.
    fn leave_screen(unlocking: &mut Unlocking, now: Duration) {
        let deadline = begin(unlocking, now);

        assert!(unlocking.begin_screen(deadline, now));
        unlocking.leave(deadline);
        assert!(!unlocking.goes_on(deadline, now));
        unlocking.end_screen(Some(Outcome::Ended), now, TIMEOUT);
    }

    #[test]
    fn a_caller_sees_the_end_of_its_wait_after_the_next_one_began() {
        for by_keys in [false, true] {
            let mut unlocking = Unlocking::default();
            let first = begin(&mut unlocking, START);

            if by_keys {
                unlocking.keys_seen();
            } else {
                assert!(unlocking.end(first));
            }

            let next = begin(&mut unlocking, START + SECOND);

            assert!(unlocking.is_over(first));
            assert!(!unlocking.is_over(next));
            assert!(!unlocking.give_up(first));
            assert!(unlocking.goes_on(next, START + SECOND));
        }
    }

    #[test]
    fn a_wait_that_its_callers_left_goes_on_only_when_joined_before_that_is_seen() {
        let mut unlocking = Unlocking::default();
        let first = begin(&mut unlocking, START);

        unlocking.leave(first);
        assert_eq!(unlocking.join(START, TIMEOUT), Some((first, false)));
        assert!(unlocking.goes_on(first, START));

        unlocking.leave(first);
        assert!(!unlocking.begin_screen(first, START));
        assert!(!unlocking.has_screen());

        let next = begin(&mut unlocking, START + SECOND);

        assert!(!unlocking.goes_on(first, START + SECOND));
        assert!(unlocking.goes_on(next, START + SECOND));
    }

    #[test]
    fn no_screen_starts_while_another_is_up_or_with_too_little_time_left() {
        let mut unlocking = Unlocking::default();
        let first = begin(&mut unlocking, START);

        assert!(unlocking.begin_screen(first, START));
        unlocking.end(first);

        let next = begin(&mut unlocking, START + SECOND);

        assert!(!unlocking.begin_screen(next, START + SECOND));
        unlocking.end_screen(Some(Outcome::Ended), START + SECOND, TIMEOUT);
        assert!(!unlocking.begin_screen(next, next - SECOND * 14));
        assert!(unlocking.begin_screen(next, next - SECOND * 15));
    }

    #[test]
    fn a_screen_of_a_short_wait_starts_in_its_first_half() {
        let mut unlocking = Unlocking::default();
        let (deadline, _) = unlocking.join(START, SECOND * 10).unwrap();

        assert!(!unlocking.begin_screen(deadline, START + SECOND * 6));
        assert!(unlocking.begin_screen(deadline, START + SECOND * 5));
    }

    #[test]
    fn a_program_that_still_runs_holds_the_next_screen_for_thirty_seconds() {
        let mut unlocking = Unlocking::default();
        let first = begin(&mut unlocking, START);

        assert!(unlocking.begin_screen(first, START));
        unlocking.end_screen(Some(Outcome::Started), START, TIMEOUT);
        unlocking.end(first);

        let next = begin(&mut unlocking, START + SECOND);

        assert!(!unlocking.begin_screen(next, START + SECOND * 29));
        assert!(unlocking.goes_on(next, START + SECOND * 29));
        assert!(unlocking.begin_screen(next, START + SECOND * 30));
    }

    #[test]
    fn a_wait_right_after_a_held_screen_gets_its_own_in_time() {
        for (timeout, hold) in [(4, 1), (20, 5), (40, 10), (120, 30), (600, 30)] {
            let (timeout, hold) = (SECOND * timeout, SECOND * hold);
            let mut unlocking = Unlocking::default();
            let (first, _) = unlocking.join(START, timeout).unwrap();

            assert!(unlocking.begin_screen(first, START));
            unlocking.end(first);
            unlocking.end_screen(Some(Outcome::Started), START, timeout);

            let (next, _) = unlocking.join(START + SECOND / 10, timeout).unwrap();

            assert!(!unlocking.begin_screen(next, START + hold - SECOND / 10));
            assert!(unlocking.begin_screen(next, START + hold));
        }
    }

    #[test]
    fn screens_that_lost_their_callers_hold_the_next_from_the_second_on() {
        let mut unlocking = Unlocking::default();
        let mut now = START;

        leave_screen(&mut unlocking, now);

        for _ in 0..3 {
            now += SECOND * 30;
            leave_screen(&mut unlocking, now);

            let held = begin(&mut unlocking, now + SECOND);

            assert!(!unlocking.begin_screen(held, now + SECOND * 29));
            unlocking.leave(held);
            assert!(!unlocking.goes_on(held, now + SECOND * 29));
        }
    }

    #[test]
    fn keys_an_unlock_and_a_deny_start_the_count_of_lost_screens_again() {
        let resets: [fn(&mut Unlocking); 3] = [
            Unlocking::keys_seen,
            |unlocking| unlocking.open(START),
            |unlocking| unlocking.end_screen(Some(Outcome::Denied), START, TIMEOUT),
        ];

        for reset in resets {
            let mut unlocking = Unlocking::default();

            leave_screen(&mut unlocking, START);
            reset(&mut unlocking);
            leave_screen(&mut unlocking, START + SECOND);
            leave_screen(&mut unlocking, START + SECOND * 2);
        }
    }
}
