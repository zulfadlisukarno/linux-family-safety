//! What the helper shows. Kept apart from the tray so it can be tested.

use lfs_proto::AskStatus;

/// Short form for the top bar, like `45m` or `1h05`.
pub fn short(secs: u64) -> String {
    let m = secs.div_ceil(60);
    if m < 60 {
        format!("{m}m")
    } else {
        format!("{}h{:02}", m / 60, m % 60)
    }
}

/// Long form, like `45 minutes` or `1 hour 5 minutes`.
pub fn long(secs: u64) -> String {
    let m = secs.div_ceil(60);
    let (h, m) = (m / 60, m % 60);
    let mins = |m| {
        if m == 1 {
            "1 minute".to_owned()
        } else {
            format!("{m} minutes")
        }
    };
    match (h, m) {
        (0, m) => mins(m),
        (1, 0) => "1 hour".into(),
        (h, 0) => format!("{h} hours"),
        (1, m) => format!("1 hour {}", mins(m)),
        (h, m) => format!("{h} hours {}", mins(m)),
    }
}

/// A choice in the "Ask for more time" menu.
pub fn choice(minutes: u32) -> String {
    match minutes {
        60 => "1 hour".into(),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }
}

/// The line under the time left that says how the last request went.
pub fn ask_line(ask: AskStatus) -> Option<String> {
    match ask {
        AskStatus::None => None,
        AskStatus::Waiting { minutes } => Some(format!(
            "Asked for {} more. Waiting for a parent…",
            choice(minutes)
        )),
        AskStatus::Approved => Some("A parent gave you more time.".into()),
        AskStatus::Denied => Some("A parent said not now.".into()),
        AskStatus::NoAnswer => Some("No answer from a parent. Try again later.".into()),
    }
}

/// A notification to show when a request is answered.
pub fn on_change(before: AskStatus, now: AskStatus, left: Option<u64>) -> Option<(String, String)> {
    if !matches!(before, AskStatus::Waiting { .. }) || before == now {
        return None;
    }
    match now {
        AskStatus::Approved => Some((
            "More time approved".into(),
            match left {
                Some(s) => format!("You have {} left.", long(s)),
                None => String::new(),
            },
        )),
        AskStatus::Denied => Some(("A parent said not now".into(), String::new())),
        AskStatus::NoAnswer => Some(("No answer from a parent".into(), "Try again later.".into())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(short(30), "1m");
        assert_eq!(short(45 * 60), "45m");
        assert_eq!(short(65 * 60), "1h05");
        assert_eq!(long(60), "1 minute");
        assert_eq!(long(45 * 60 - 10), "45 minutes");
        assert_eq!(long(3600), "1 hour");
        assert_eq!(long(3660), "1 hour 1 minute");
        assert_eq!(long(2 * 3600 + 600), "2 hours 10 minutes");
        assert_eq!(choice(15), "15 minutes");
        assert_eq!(choice(60), "1 hour");
    }

    #[test]
    fn notifications() {
        let w = AskStatus::Waiting { minutes: 30 };
        assert_eq!(
            on_change(w, AskStatus::Approved, Some(70 * 60)),
            Some((
                "More time approved".into(),
                "You have 1 hour 10 minutes left.".into()
            ))
        );
        assert!(on_change(w, AskStatus::Denied, None).is_some());
        assert!(on_change(w, w, None).is_none());
        assert!(
            on_change(AskStatus::None, AskStatus::Approved, None).is_none(),
            "only for answers we saw coming"
        );
    }
}
