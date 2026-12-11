//! The agent's bookkeeping: waiting requests, grants and what to enforce.
//! Every method takes `now` so the logic can be tested without waiting.

use lfs_proto::{AskStatus, GrantInfo, PendingInfo, MAX_GRANT_MIN};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Warn the child when this much time is left.
pub const WARN_AT: [Duration; 2] = [Duration::from_secs(5 * 60), Duration::from_secs(60)];

#[derive(Debug)]
struct Pending {
    service: String,
    since: Instant,
    /// Login attempts currently waiting on this request.
    waiters: usize,
}

/// Give up on a request for more time that nobody answers.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// After "not now", wait this long before the child may ask again.
pub const ASK_COOLDOWN: Duration = Duration::from_secs(60);
/// Keep showing how a request ended for this long.
const ASK_SHOW_RESULT: Duration = Duration::from_secs(120);
/// Largest amount a child can ask for in one go.
pub const ASK_MAX_MIN: u32 = 180;

/// The child asked for more time from their desktop.
#[derive(Debug)]
struct Ask {
    status: AskStatus,
    /// When it was asked, or when it was answered.
    at: Instant,
}

#[derive(Debug)]
struct Grant {
    until: Instant,
    /// How many entries of `WARN_AT` were already sent.
    warned: usize,
    /// Came from the hub, so the hub can change or end it.
    from_hub: bool,
    /// A parent ended it before it ran out (End now).
    ended_early: bool,
    /// A parent added time to it while it was running: tell the child.
    added: bool,
}

/// A grant as saved on disk, with its end as wall-clock time, so it survives
/// a restart of the agent or the computer (and keeps running while it's off).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SavedGrant {
    pub user: String,
    /// Seconds since 1970 when the time runs out.
    pub until: u64,
    #[serde(default)]
    pub from_hub: bool,
    /// Seconds left when this was written. On restore, never more than this
    /// is given back, so setting the clock back while the computer is off
    /// can't add time. 0 in files from older versions.
    #[serde(default)]
    pub left: u64,
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Did the grants change enough to be worth saving again? Ends that moved by a
/// second or two are just rounding between the two clocks.
pub fn saved_differs(a: &[SavedGrant], b: &[SavedGrant]) -> bool {
    a.len() != b.len()
        || a.iter().zip(b).any(|(x, y)| {
            x.user != y.user || x.from_hub != y.from_hub || x.until.abs_diff(y.until) > 2
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A parent ended the time early: say so before locking.
    Ended {
        user: String,
    },
    Warn {
        user: String,
        secs_left: u64,
    },
    /// Time was added after a warning: replace the warning.
    MoreTime {
        user: String,
        secs_left: u64,
    },
    Lock {
        user: String,
    },
    Terminate {
        user: String,
    },
}

#[derive(Debug)]
pub struct State {
    grace: Duration,
    pending: HashMap<String, Pending>,
    grants: HashMap<String, Grant>,
    /// Bumped each time a parent denies, so waiting logins can notice.
    denials: HashMap<String, u64>,
    /// When a grant ran out; cleared once the session is ended or time is added.
    expired: HashMap<String, Instant>,
    asks: HashMap<String, Ask>,
    /// Children whose "time is almost up" warning may still be on screen.
    warned_users: std::collections::HashSet<String>,
    /// Children a parent ended early, and when their screen locks: a few
    /// seconds after they are told, so they can read why.
    ending: HashMap<String, Instant>,
}

/// How long between "a parent ended your computer time" and the screen locking.
pub const ENDED_NOTICE: Duration = Duration::from_secs(10);

/// Time added to a running grant by less than this is not worth telling the child.
const ADDED_NOTICE_MIN: Duration = Duration::from_secs(30);

impl State {
    pub fn new(grace: Duration) -> Self {
        Self {
            grace,
            pending: HashMap::new(),
            grants: HashMap::new(),
            denials: HashMap::new(),
            expired: HashMap::new(),
            asks: HashMap::new(),
            warned_users: Default::default(),
            ending: HashMap::new(),
        }
    }

    /// The child asks for `minutes` more from their desktop.
    pub fn ask_more(&mut self, user: &str, minutes: u32, now: Instant) -> Result<(), String> {
        if minutes == 0 || minutes > ASK_MAX_MIN {
            return Err(format!("minutes must be between 1 and {ASK_MAX_MIN}"));
        }
        match self.ask_status(user, now) {
            AskStatus::Waiting { .. } => {
                return Err("You already asked. Waiting for a parent.".into());
            }
            AskStatus::Denied
                if now.saturating_duration_since(self.asks[user].at) < ASK_COOLDOWN =>
            {
                return Err("A parent said not now. You can ask again in a minute.".into());
            }
            _ => {}
        }
        self.asks.insert(
            user.to_owned(),
            Ask {
                status: AskStatus::Waiting { minutes },
                at: now,
            },
        );
        Ok(())
    }

    /// End a waiting request for more time with `status`.
    pub fn answer_ask(&mut self, user: &str, status: AskStatus, now: Instant) {
        if let Some(a) = self.asks.get_mut(user) {
            if matches!(a.status, AskStatus::Waiting { .. }) {
                a.status = status;
                a.at = now;
            }
        }
    }

    pub fn ask_status(&self, user: &str, now: Instant) -> AskStatus {
        match self.asks.get(user) {
            Some(a) if matches!(a.status, AskStatus::Waiting { .. }) => {
                if now.saturating_duration_since(a.at) >= ASK_TIMEOUT {
                    AskStatus::NoAnswer
                } else {
                    a.status
                }
            }
            Some(a) if now.saturating_duration_since(a.at) < ASK_SHOW_RESULT => a.status,
            _ => AskStatus::None,
        }
    }

    pub fn remaining(&self, user: &str, now: Instant) -> Option<Duration> {
        self.grants
            .get(user)
            .map(|g| g.until.saturating_duration_since(now))
            .filter(|d| !d.is_zero())
    }

    pub fn denial_count(&self, user: &str) -> u64 {
        self.denials.get(user).copied().unwrap_or(0)
    }

    /// A login is now waiting for a parent.
    pub fn add_waiter(&mut self, user: &str, service: &str, now: Instant) {
        let p = self
            .pending
            .entry(user.to_owned())
            .or_insert_with(|| Pending {
                service: service.to_owned(),
                since: now,
                waiters: 0,
            });
        p.waiters += 1;
    }

    /// A waiting login finished (answered, timed out or went away).
    pub fn remove_waiter(&mut self, user: &str) {
        if let Some(p) = self.pending.get_mut(user) {
            p.waiters = p.waiters.saturating_sub(1);
            if p.waiters == 0 {
                self.pending.remove(user);
            }
        }
    }

    /// Give `minutes` more time. Adds to an active grant, otherwise starts now.
    pub fn approve(&mut self, user: &str, minutes: u32, now: Instant) -> Result<Duration, String> {
        if minutes == 0 || minutes > MAX_GRANT_MIN {
            return Err(format!("minutes must be between 1 and {MAX_GRANT_MIN}"));
        }
        let add = Duration::from_secs(u64::from(minutes) * 60);
        let start = self
            .grants
            .get(user)
            .map(|g| g.until.max(now))
            .unwrap_or(now);
        let until = start + add;
        let left = until - now;
        let added = self.grants.get(user).is_some_and(|g| g.until > now);
        // Re-arm the warnings that are still ahead of us.
        let warned = WARN_AT.iter().filter(|w| left <= **w).count();
        // Time approved here is local until the hub has been told about it
        // (see `local_grants`), even if it adds to hub time.
        let from_hub = false;
        self.grants.insert(
            user.to_owned(),
            Grant {
                until,
                warned,
                from_hub,
                ended_early: false,
                added,
            },
        );
        self.pending.remove(user);
        self.expired.remove(user);
        self.ending.remove(user);
        self.answer_ask(user, AskStatus::Approved, now);
        Ok(left)
    }

    /// Set the time left as the hub reports it.
    pub fn set_hub_grant(&mut self, user: &str, left: Duration, now: Instant) {
        if left.is_zero() {
            return;
        }
        let until = now + left;
        match self.grants.get_mut(user) {
            // Ignore jitter of a few seconds from network delay.
            Some(g)
                if g.from_hub
                    && g.until.max(until) - g.until.min(until) < Duration::from_secs(3) => {}
            Some(g) => {
                // A parent added time on the hub while it was running.
                g.added |= g.until > now && until >= g.until + ADDED_NOTICE_MIN;
                g.until = until;
                g.warned = WARN_AT.iter().filter(|w| left <= **w).count();
                g.from_hub = true;
                g.ended_early = false;
            }
            None => {
                let warned = WARN_AT.iter().filter(|w| left <= **w).count();
                self.grants.insert(
                    user.to_owned(),
                    Grant {
                        until,
                        warned,
                        from_hub: true,
                        ended_early: false,
                        added: false,
                    },
                );
            }
        }
        self.pending.remove(user);
        self.expired.remove(user);
        self.ending.remove(user);
    }

    /// Time approved on this computer (not by the hub), to report to the hub.
    pub fn local_grants(&self, now: Instant) -> Vec<(String, Duration)> {
        let mut v: Vec<_> = self
            .grants
            .iter()
            .filter(|(_, g)| !g.from_hub && g.until > now)
            .map(|(u, g)| (u.clone(), g.until - now))
            .collect();
        v.sort();
        v
    }

    /// The hub approved a request: set the time it reports.
    pub fn hub_approved(&mut self, user: &str, left: Duration, now: Instant) {
        self.set_hub_grant(user, left, now);
        self.answer_ask(user, AskStatus::Approved, now);
    }

    /// Bring hub grants in line with the hub's list: update those it lists,
    /// and end those it no longer lists (a parent pressed *End now*).
    pub fn sync_hub(&mut self, hub: &HashMap<String, Duration>, now: Instant) {
        for (user, left) in hub {
            self.set_hub_grant(user, *left, now);
        }
        for (user, g) in self.grants.iter_mut() {
            if g.from_hub && !hub.contains_key(user) && g.until > now {
                g.until = now;
                g.ended_early = true;
            }
        }
    }

    /// End a grant now. The next tick locks, and logs out after the grace period.
    pub fn revoke(&mut self, user: &str, now: Instant) -> Result<(), String> {
        match self.grants.get_mut(user) {
            Some(g) => {
                g.until = now;
                g.ended_early = true;
                Ok(())
            }
            None => Err(format!("{user} has no time running")),
        }
    }

    pub fn deny(&mut self, user: &str, now: Instant) -> Result<(), String> {
        let asked = matches!(self.ask_status(user, now), AskStatus::Waiting { .. });
        if self.pending.remove(user).is_none() && !asked {
            return Err(format!("no waiting request for {user}"));
        }
        *self.denials.entry(user.to_owned()).or_default() += 1;
        self.answer_ask(user, AskStatus::Denied, now);
        Ok(())
    }

    /// Advance timers and return what to enforce.
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut actions = Vec::new();
        let mut ran_out = Vec::new();
        for (user, g) in &mut self.grants {
            let left = g.until.saturating_duration_since(now);
            if left.is_zero() {
                ran_out.push((user.clone(), g.ended_early));
                continue;
            }
            // A parent added time, or time was added since the last warning
            // (all warnings re-armed), which would otherwise stay on screen.
            let after_warning = g.warned == 0 && self.warned_users.remove(user);
            let more_time = std::mem::take(&mut g.added) || after_warning;
            let mut warned_now = false;
            while g.warned < WARN_AT.len() && left <= WARN_AT[g.warned] {
                g.warned += 1;
                // Only send the most urgent warning if several fall due at once.
                if g.warned == WARN_AT.len() || left > WARN_AT[g.warned] {
                    self.warned_users.insert(user.clone());
                    warned_now = true;
                    actions.push(Action::Warn {
                        user: user.clone(),
                        secs_left: left.as_secs().max(1),
                    });
                }
            }
            // A new warning replaces the old one by itself.
            if more_time && !warned_now {
                actions.push(Action::MoreTime {
                    user: user.clone(),
                    secs_left: left.as_secs(),
                });
            }
        }
        for (user, ended_early) in ran_out {
            self.grants.remove(&user);
            if ended_early {
                actions.push(Action::Ended { user: user.clone() });
                self.ending.insert(user, now + ENDED_NOTICE);
            } else {
                self.expired.insert(user.clone(), now);
                actions.push(Action::Lock { user });
            }
        }
        let due: Vec<String> = self
            .ending
            .iter()
            .filter(|(_, at)| now >= **at)
            .map(|(u, _)| u.clone())
            .collect();
        for user in due {
            self.ending.remove(&user);
            self.expired.insert(user.clone(), now);
            actions.push(Action::Lock { user });
        }
        let grace = self.grace;
        let done: Vec<String> = self
            .expired
            .iter()
            .filter(|(_, at)| now.saturating_duration_since(**at) >= grace)
            .map(|(u, _)| u.clone())
            .collect();
        for user in done {
            self.expired.remove(&user);
            self.warned_users.remove(&user);
            actions.push(Action::Terminate { user });
        }
        actions.sort_by_key(|a| format!("{a:?}"));
        actions
    }

    /// The running grants, for saving. `wall` is the clock time at `now`.
    pub fn saved(&self, now: Instant, wall: SystemTime) -> Vec<SavedGrant> {
        let mut v: Vec<_> = self
            .grants
            .iter()
            .filter(|(_, g)| g.until > now)
            .map(|(u, g)| SavedGrant {
                user: u.clone(),
                until: unix_secs(wall + (g.until - now)),
                from_hub: g.from_hub,
                left: (g.until - now).as_secs(),
            })
            .collect();
        v.sort_by(|a, b| a.user.cmp(&b.user));
        v
    }

    /// Bring back grants saved before a restart. Ones that ran out while the
    /// agent was stopped stay ended.
    pub fn restore(&mut self, saved: &[SavedGrant], now: Instant, wall: SystemTime) {
        let wall = unix_secs(wall);
        for g in saved {
            if g.until <= wall || !lfs_proto::is_valid_username(&g.user) {
                continue;
            }
            let mut left = Duration::from_secs(g.until - wall);
            if g.left > 0 {
                // The clock went back since saving: don't give back more than was left.
                left = left.min(Duration::from_secs(g.left));
            }
            self.grants.insert(
                g.user.clone(),
                Grant {
                    until: now + left,
                    warned: WARN_AT.iter().filter(|w| left <= **w).count(),
                    from_hub: g.from_hub,
                    ended_early: false,
                    added: false,
                },
            );
        }
    }

    /// A child is logged in but has no time: this happens when the agent
    /// restarts after their time ran out. Lock now and log out after the
    /// grace period, as if the time had just run out. Returns whether to lock.
    pub fn logged_in_without_time(&mut self, user: &str, now: Instant) -> bool {
        if self.remaining(user, now).is_some()
            || self.grants.contains_key(user)
            || self.expired.contains_key(user)
            || self.ending.contains_key(user)
        {
            return false;
        }
        self.expired.insert(user.to_owned(), now);
        true
    }

    pub fn status(&self, now: Instant) -> (Vec<PendingInfo>, Vec<GrantInfo>) {
        let mut pending: Vec<_> = self
            .pending
            .iter()
            .map(|(u, p)| PendingInfo {
                user: u.clone(),
                service: p.service.clone(),
                waiting_secs: now.saturating_duration_since(p.since).as_secs(),
            })
            .collect();
        for (u, a) in &self.asks {
            if let AskStatus::Waiting { minutes } = self.ask_status(u, now) {
                if !self.pending.contains_key(u) {
                    pending.push(PendingInfo {
                        user: u.clone(),
                        service: format!("asks +{minutes} min"),
                        waiting_secs: now.saturating_duration_since(a.at).as_secs(),
                    });
                }
            }
        }
        pending.sort_by(|a, b| a.user.cmp(&b.user));
        let mut grants: Vec<_> = self
            .grants
            .keys()
            .filter_map(|u| {
                self.remaining(u, now).map(|d| GrantInfo {
                    user: u.clone(),
                    remaining_secs: d.as_secs(),
                })
            })
            .collect();
        grants.sort_by(|a, b| a.user.cmp(&b.user));
        (pending, grants)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn st() -> State {
        State::new(MIN)
    }

    #[test]
    fn approve_creates_grant_and_clears_pending() {
        let t0 = Instant::now();
        let mut s = st();
        s.add_waiter("kid", "gdm-password", t0);
        assert_eq!(s.status(t0).0.len(), 1);
        assert_eq!(s.approve("kid", 15, t0).unwrap(), 15 * MIN);
        assert_eq!(s.remaining("kid", t0), Some(15 * MIN));
        assert!(s.status(t0).0.is_empty());
    }

    #[test]
    fn approve_extends_active_grant() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 30, t0).unwrap();
        let left = s.approve("kid", 15, t0 + 10 * MIN).unwrap();
        assert_eq!(left, 35 * MIN);
    }

    #[test]
    fn approve_rejects_bad_minutes() {
        let mut s = st();
        assert!(s.approve("kid", 0, Instant::now()).is_err());
        assert!(s.approve("kid", MAX_GRANT_MIN + 1, Instant::now()).is_err());
    }

    #[test]
    fn deny_needs_a_waiting_request() {
        let t0 = Instant::now();
        let mut s = st();
        assert!(s.deny("kid", t0).is_err());
        s.add_waiter("kid", "gdm-password", t0);
        s.deny("kid", t0).unwrap();
        assert_eq!(s.denial_count("kid"), 1);
        assert!(s.status(t0).0.is_empty());
    }

    #[test]
    fn waiters_share_one_request() {
        let t0 = Instant::now();
        let mut s = st();
        s.add_waiter("kid", "gdm-password", t0);
        s.add_waiter("kid", "gdm-password", t0);
        s.remove_waiter("kid");
        assert_eq!(s.status(t0).0.len(), 1);
        s.remove_waiter("kid");
        assert!(s.status(t0).0.is_empty());
    }

    #[test]
    fn warns_then_locks_then_terminates() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 15, t0).unwrap();
        assert!(s.tick(t0 + 9 * MIN).is_empty());
        assert_eq!(
            s.tick(t0 + 10 * MIN),
            vec![Action::Warn {
                user: "kid".into(),
                secs_left: 300
            }]
        );
        assert!(s.tick(t0 + 11 * MIN).is_empty(), "each warning only once");
        assert_eq!(
            s.tick(t0 + 14 * MIN),
            vec![Action::Warn {
                user: "kid".into(),
                secs_left: 60
            }]
        );
        assert_eq!(
            s.tick(t0 + 15 * MIN),
            vec![Action::Lock { user: "kid".into() }]
        );
        assert_eq!(s.remaining("kid", t0 + 15 * MIN), None);
        assert!(s.tick(t0 + 15 * MIN + Duration::from_secs(30)).is_empty());
        assert_eq!(
            s.tick(t0 + 16 * MIN),
            vec![Action::Terminate { user: "kid".into() }]
        );
        assert!(s.tick(t0 + 17 * MIN).is_empty());
    }

    #[test]
    fn short_grant_only_sends_last_warning() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 3, t0).unwrap();
        assert!(
            s.tick(t0).is_empty(),
            "3 min grant: 5 min warning is already past"
        );
        assert_eq!(
            s.tick(t0 + 2 * MIN),
            vec![Action::Warn {
                user: "kid".into(),
                secs_left: 60
            }]
        );
    }

    #[test]
    fn adding_time_during_grace_cancels_logout() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 1, t0).unwrap();
        assert_eq!(s.tick(t0 + MIN), vec![Action::Lock { user: "kid".into() }]);
        s.approve("kid", 30, t0 + MIN + Duration::from_secs(10))
            .unwrap();
        assert!(s.tick(t0 + 3 * MIN).is_empty());
    }

    #[test]
    fn revoke_locks_then_terminates() {
        let t0 = Instant::now();
        let mut s = st();
        assert!(s.revoke("kid", t0).is_err());
        s.approve("kid", 30, t0).unwrap();
        s.revoke("kid", t0 + MIN).unwrap();
        assert_eq!(s.remaining("kid", t0 + MIN), None);
        assert_eq!(s.tick(t0 + MIN), vec![Action::Ended { user: "kid".into() }]);
        // The child is told first; the screen locks a few seconds later.
        assert!(!s.logged_in_without_time("kid", t0 + MIN));
        assert!(s.tick(t0 + MIN + Duration::from_secs(5)).is_empty());
        assert_eq!(
            s.tick(t0 + MIN + ENDED_NOTICE),
            vec![Action::Lock { user: "kid".into() }]
        );
        assert_eq!(
            s.tick(t0 + 2 * MIN + ENDED_NOTICE),
            vec![Action::Terminate { user: "kid".into() }]
        );
    }

    #[test]
    fn hub_sync_updates_and_ends() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("local", 30, t0).unwrap();
        let mut hub = HashMap::new();
        hub.insert("kid".to_owned(), 20 * MIN);
        s.sync_hub(&hub, t0);
        assert_eq!(s.remaining("kid", t0), Some(20 * MIN));
        // Parent added time on the hub
        hub.insert("kid".to_owned(), 50 * MIN);
        s.sync_hub(&hub, t0 + MIN);
        assert_eq!(s.remaining("kid", t0 + MIN), Some(50 * MIN));
        // Small differences from network delay are ignored
        hub.insert("kid".to_owned(), 50 * MIN - Duration::from_secs(12));
        s.sync_hub(&hub, t0 + MIN + Duration::from_secs(10));
        assert_eq!(
            s.remaining("kid", t0 + MIN + Duration::from_secs(10)),
            Some(50 * MIN - Duration::from_secs(10))
        );
        // Parent pressed End now: the hub stops listing it
        hub.clear();
        s.sync_hub(&hub, t0 + 2 * MIN);
        assert_eq!(
            s.tick(t0 + 2 * MIN),
            vec![Action::Ended { user: "kid".into() }]
        );
        assert_eq!(
            s.tick(t0 + 2 * MIN + ENDED_NOTICE),
            vec![Action::Lock { user: "kid".into() }]
        );
        assert_eq!(
            s.remaining("local", t0 + 2 * MIN),
            Some(28 * MIN),
            "local grants are left alone"
        );
    }

    #[test]
    fn saves_and_restores_across_restart() {
        let t0 = Instant::now();
        let w0 = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let mut s = st();
        s.approve("kid", 30, t0).unwrap();
        s.set_hub_grant("ali", 3 * MIN, t0);
        s.approve("old", 1, t0).unwrap();
        let saved = s.saved(t0, w0);
        assert_eq!(
            saved,
            vec![
                SavedGrant {
                    user: "ali".into(),
                    until: 1_000_180,
                    from_hub: true,
                    left: 180,
                },
                SavedGrant {
                    user: "kid".into(),
                    until: 1_001_800,
                    from_hub: false,
                    left: 1800,
                },
                SavedGrant {
                    user: "old".into(),
                    until: 1_000_060,
                    from_hub: false,
                    left: 60,
                },
            ]
        );

        // Ten minutes later (agent or computer was off), in a new process.
        let t1 = Instant::now();
        let mut s = st();
        s.restore(&saved, t1, w0 + 10 * MIN);
        assert_eq!(s.remaining("kid", t1), Some(20 * MIN), "no extra time");
        assert_eq!(s.remaining("ali", t1), None);
        assert_eq!(s.remaining("old", t1), None);
        assert_eq!(s.saved(t1, w0 + 10 * MIN).len(), 1);
        // Clock set back two hours while off: only what was left comes back.
        let mut s2 = st();
        s2.restore(&saved, t1, w0 - 120 * MIN);
        assert_eq!(s2.remaining("kid", t1), Some(30 * MIN));
        // Older files without `left` still load.
        let old: Vec<SavedGrant> =
            serde_json::from_str(r#"[{"user":"kid","until":1001800}]"#).unwrap();
        let mut s3 = st();
        s3.restore(&old, t1, w0);
        assert_eq!(s3.remaining("kid", t1), Some(30 * MIN));
        // The restored grant still warns and ends.
        assert_eq!(
            s.tick(t1 + 15 * MIN),
            vec![Action::Warn {
                user: "kid".into(),
                secs_left: 300
            }]
        );
    }

    #[test]
    fn saving_ignores_clock_rounding() {
        let a = |until| {
            vec![SavedGrant {
                user: "kid".into(),
                until,
                from_hub: false,
                left: 0,
            }]
        };
        assert!(!saved_differs(&a(100), &a(101)));
        assert!(saved_differs(&a(100), &a(160)));
        assert!(saved_differs(&a(100), &[]));
    }

    #[test]
    fn logged_in_without_time_locks_then_logs_out() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 30, t0).unwrap();
        assert!(!s.logged_in_without_time("kid", t0), "has time");
        assert!(s.logged_in_without_time("ali", t0));
        assert!(!s.logged_in_without_time("ali", t0), "only once");
        assert_eq!(
            s.tick(t0 + MIN),
            vec![Action::Terminate { user: "ali".into() }]
        );
        // A parent can still add time during the grace period.
        assert!(s.logged_in_without_time("sam", t0));
        s.approve("sam", 15, t0).unwrap();
        assert!(s.tick(t0 + 2 * MIN).is_empty());
    }

    #[test]
    fn local_time_becomes_hub_time_once_reported() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 15, t0).unwrap();
        s.set_hub_grant("ali", 5 * MIN, t0);
        assert_eq!(s.local_grants(t0), vec![("kid".to_owned(), 15 * MIN)]);
        // The hub took it (and may know of more time).
        s.set_hub_grant("kid", 20 * MIN, t0);
        assert!(s.local_grants(t0).is_empty());
        // Now End now on the hub ends it.
        s.sync_hub(&HashMap::new(), t0 + MIN);
        assert_eq!(s.remaining("kid", t0 + MIN), None);
    }

    #[test]
    fn asking_for_more_time() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 10, t0).unwrap();
        assert_eq!(s.ask_status("kid", t0), AskStatus::None);
        assert!(s.ask_more("kid", 0, t0).is_err());
        s.ask_more("kid", 30, t0).unwrap();
        assert_eq!(s.ask_status("kid", t0), AskStatus::Waiting { minutes: 30 });
        assert!(s.ask_more("kid", 15, t0).is_err(), "one at a time");
        assert_eq!(s.status(t0).0[0].service, "asks +30 min");

        // A parent approves on this computer.
        assert_eq!(s.approve("kid", 30, t0 + MIN).unwrap(), 39 * MIN);
        assert_eq!(s.ask_status("kid", t0 + MIN), AskStatus::Approved);
        assert!(s.status(t0 + MIN).0.is_empty());
        assert_eq!(s.ask_status("kid", t0 + 4 * MIN), AskStatus::None);

        // Not now, then a short wait before asking again.
        s.ask_more("kid", 60, t0 + 5 * MIN).unwrap();
        s.deny("kid", t0 + 5 * MIN).unwrap();
        assert_eq!(s.ask_status("kid", t0 + 5 * MIN), AskStatus::Denied);
        assert!(s.ask_more("kid", 15, t0 + 5 * MIN).is_err());
        s.ask_more("kid", 15, t0 + 6 * MIN).unwrap();

        // Nobody answers.
        assert_eq!(s.ask_status("kid", t0 + 16 * MIN), AskStatus::NoAnswer);
        s.ask_more("kid", 15, t0 + 16 * MIN).unwrap();

        // The hub approves.
        s.hub_approved("kid", 20 * MIN, t0 + 17 * MIN);
        assert_eq!(s.ask_status("kid", t0 + 17 * MIN), AskStatus::Approved);
        assert_eq!(s.remaining("kid", t0 + 17 * MIN), Some(20 * MIN));
    }

    #[test]
    fn more_time_replaces_the_warning() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 2, t0).unwrap();
        assert!(matches!(s.tick(t0 + MIN)[..], [Action::Warn { .. }]));
        s.approve("kid", 15, t0 + MIN).unwrap();
        assert_eq!(
            s.tick(t0 + MIN),
            vec![Action::MoreTime {
                user: "kid".into(),
                secs_left: 16 * 60
            }]
        );
        assert!(s.tick(t0 + 2 * MIN).is_empty(), "only once");
        // Also after the lock, when time comes back.
        let mut s = st();
        s.approve("kid", 2, t0).unwrap();
        assert!(!s.tick(t0 + MIN).is_empty(), "1 min warning");
        s.tick(t0 + 2 * MIN); // lock
        s.set_hub_grant("kid", 15 * MIN, t0 + 2 * MIN);
        assert!(matches!(
            s.tick(t0 + 2 * MIN)[..],
            [Action::MoreTime { .. }]
        ));
    }

    #[test]
    fn hub_end_now_says_why() {
        let t0 = Instant::now();
        let mut s = st();
        s.set_hub_grant("kid", 30 * MIN, t0);
        s.sync_hub(&HashMap::new(), t0 + MIN);
        assert_eq!(s.tick(t0 + MIN), vec![Action::Ended { user: "kid".into() }]);
        // Time given back during the notice: no lock.
        s.set_hub_grant("kid", 15 * MIN, t0 + MIN + Duration::from_secs(3));
        assert!(s.tick(t0 + MIN + ENDED_NOTICE).is_empty());
    }

    #[test]
    fn parent_adding_time_tells_the_child() {
        let t0 = Instant::now();
        let mut s = st();
        s.set_hub_grant("kid", 15 * MIN, t0);
        assert!(s.tick(t0).is_empty(), "a first grant says nothing");
        // +15 min on the hub, no warning before.
        s.set_hub_grant("kid", 30 * MIN, t0 + Duration::from_secs(10));
        assert!(matches!(
            s.tick(t0 + Duration::from_secs(11))[..],
            [Action::MoreTime { secs_left, .. }] if secs_left > 29 * 60
        ));
        assert!(s.tick(t0 + Duration::from_secs(12)).is_empty(), "once");
        // Small sync differences are not more time.
        s.set_hub_grant("kid", 30 * MIN, t0 + Duration::from_secs(20));
        assert!(s.tick(t0 + Duration::from_secs(21)).is_empty());
        // Approved on this computer while running.
        s.approve("kid", 15, t0 + MIN).unwrap();
        assert!(matches!(s.tick(t0 + MIN)[..], [Action::MoreTime { .. }]));
    }

    #[test]
    fn extending_rearms_warnings() {
        let t0 = Instant::now();
        let mut s = st();
        s.approve("kid", 15, t0).unwrap();
        s.tick(t0 + 10 * MIN); // 5 min warning sent
        s.approve("kid", 30, t0 + 10 * MIN).unwrap(); // now 35 min left
        assert_eq!(
            s.tick(t0 + 40 * MIN),
            vec![Action::Warn {
                user: "kid".into(),
                secs_left: 300
            }]
        );
    }
}
