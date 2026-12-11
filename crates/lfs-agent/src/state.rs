//! The agent's bookkeeping: waiting requests, grants and what to enforce.
//! Every method takes `now` so the logic can be tested without waiting.

use lfs_proto::{GrantInfo, PendingInfo, MAX_GRANT_MIN};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Warn the child when this much time is left.
pub const WARN_AT: [Duration; 2] = [Duration::from_secs(5 * 60), Duration::from_secs(60)];

#[derive(Debug)]
struct Pending {
    service: String,
    since: Instant,
    /// Login attempts currently waiting on this request.
    waiters: usize,
}

#[derive(Debug)]
struct Grant {
    until: Instant,
    /// How many entries of `WARN_AT` were already sent.
    warned: usize,
    /// Came from the hub, so the hub can change or end it.
    from_hub: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Warn { user: String, secs_left: u64 },
    Lock { user: String },
    Terminate { user: String },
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
}

impl State {
    pub fn new(grace: Duration) -> Self {
        Self {
            grace,
            pending: HashMap::new(),
            grants: HashMap::new(),
            denials: HashMap::new(),
            expired: HashMap::new(),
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
        // Re-arm the warnings that are still ahead of us.
        let warned = WARN_AT.iter().filter(|w| left <= **w).count();
        let from_hub = self.grants.get(user).is_some_and(|g| g.from_hub);
        self.grants.insert(
            user.to_owned(),
            Grant {
                until,
                warned,
                from_hub,
            },
        );
        self.pending.remove(user);
        self.expired.remove(user);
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
                g.until = until;
                g.warned = WARN_AT.iter().filter(|w| left <= **w).count();
                g.from_hub = true;
            }
            None => {
                let warned = WARN_AT.iter().filter(|w| left <= **w).count();
                self.grants.insert(
                    user.to_owned(),
                    Grant {
                        until,
                        warned,
                        from_hub: true,
                    },
                );
            }
        }
        self.pending.remove(user);
        self.expired.remove(user);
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
            }
        }
    }

    /// End a grant now. The next tick locks, and logs out after the grace period.
    pub fn revoke(&mut self, user: &str, now: Instant) -> Result<(), String> {
        match self.grants.get_mut(user) {
            Some(g) => {
                g.until = now;
                Ok(())
            }
            None => Err(format!("{user} has no time running")),
        }
    }

    pub fn deny(&mut self, user: &str) -> Result<(), String> {
        if self.pending.remove(user).is_none() {
            return Err(format!("no waiting request for {user}"));
        }
        *self.denials.entry(user.to_owned()).or_default() += 1;
        Ok(())
    }

    /// Advance timers and return what to enforce.
    pub fn tick(&mut self, now: Instant) -> Vec<Action> {
        let mut actions = Vec::new();
        let mut ran_out = Vec::new();
        for (user, g) in &mut self.grants {
            let left = g.until.saturating_duration_since(now);
            if left.is_zero() {
                ran_out.push(user.clone());
                continue;
            }
            while g.warned < WARN_AT.len() && left <= WARN_AT[g.warned] {
                g.warned += 1;
                // Only send the most urgent warning if several fall due at once.
                if g.warned == WARN_AT.len() || left > WARN_AT[g.warned] {
                    actions.push(Action::Warn {
                        user: user.clone(),
                        secs_left: left.as_secs().max(1),
                    });
                }
            }
        }
        for user in ran_out {
            self.grants.remove(&user);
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
            actions.push(Action::Terminate { user });
        }
        actions.sort_by_key(|a| format!("{a:?}"));
        actions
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
        assert!(s.deny("kid").is_err());
        s.add_waiter("kid", "gdm-password", t0);
        s.deny("kid").unwrap();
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
        assert_eq!(s.tick(t0 + MIN), vec![Action::Lock { user: "kid".into() }]);
        assert_eq!(
            s.tick(t0 + 2 * MIN),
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
            vec![Action::Lock { user: "kid".into() }]
        );
        assert_eq!(
            s.remaining("local", t0 + 2 * MIN),
            Some(28 * MIN),
            "local grants are left alone"
        );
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
