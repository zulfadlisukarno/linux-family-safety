//! Enforcement through logind (`loginctl`) and desktop notifications.
//! The spike shells out to the standard tools; step 2 will use D-Bus directly.

use std::collections::HashMap;
use std::process::Command;
use std::sync::Mutex;

fn run(cmd: &mut Command) {
    match cmd.output() {
        Ok(o) if o.status.success() => {}
        Ok(o) => eprintln!(
            "{cmd:?} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => eprintln!("{cmd:?} failed: {e}"),
    }
}

/// The user's graphical and console sessions. logind also lists a
/// `manager` session for the user's systemd instance, which cannot be locked.
fn sessions(user: &str) -> Vec<String> {
    let ids: Vec<String> = Command::new("loginctl")
        .args(["show-user", user, "-p", "Sessions", "--value"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    ids.into_iter()
        .filter(|id| {
            Command::new("loginctl")
                .args(["show-session", id, "-p", "Class", "--value"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "user")
                .unwrap_or(false)
        })
        .collect()
}

/// Users with an open session who are in `group`.
pub fn logged_in_children(group: &str) -> Vec<String> {
    let out = Command::new("loginctl")
        .args(["list-users", "--no-legend", "--no-pager"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    // Columns: UID USER [LINGER STATE]
    out.lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter(|u| lfs_proto::is_valid_username(u))
        .filter(|u| lfs_proto::is_member(u, group).unwrap_or(false))
        .filter(|u| !sessions(u).is_empty())
        .map(str::to_owned)
        .collect()
}

fn text_left(secs: u64) -> String {
    match secs.div_ceil(60) {
        1 => "1 minute".into(),
        m => format!("{m} minutes"),
    }
}

/// Notification ids per user, so a new notification replaces the previous
/// one instead of queuing behind it.
static NOTIFICATION_IDS: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

/// Show a notification in the child's desktop session. With `replace`, it
/// takes the place of the last one we showed this child.
fn notify(user: &str, critical: bool, title: &str, body: &str) {
    if sessions(user).is_empty() {
        return; // not logged in here
    }
    let Ok(Some(u)) = nix::unistd::User::from_name(user) else {
        return;
    };
    let bus = format!("unix:path=/run/user/{}/bus", u.uid);
    let mut ids = NOTIFICATION_IDS.lock().unwrap_or_else(|p| p.into_inner());
    let ids = ids.get_or_insert_with(HashMap::new);
    let mut cmd = Command::new("runuser");
    cmd.args(["-u", user, "--", "env"])
        .arg(format!("DBUS_SESSION_BUS_ADDRESS={bus}"))
        .args([
            "notify-send",
            if critical {
                "--urgency=critical"
            } else {
                "--urgency=normal"
            },
            "--app-name=Family Safety",
            "--print-id",
        ]);
    if let Some(id) = ids.get(user) {
        cmd.arg(format!("--replace-id={id}"));
    }
    cmd.args([title, body]);
    match cmd.output() {
        Ok(o) if o.status.success() => {
            // Remember every id: critical notifications stay up, and so do
            // normal ones while the child is idle, so the next one replaces
            // it instead of queuing behind it (an "ended" notice behind
            // "More time" was never seen).
            match String::from_utf8_lossy(&o.stdout).trim().parse() {
                Ok(id) => {
                    ids.insert(user.to_owned(), id);
                }
                Err(_) => {
                    ids.remove(user);
                }
            }
        }
        Ok(o) => eprintln!(
            "{cmd:?} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => eprintln!("{cmd:?} failed: {e}"),
    }
}

/// "Time is almost up".
pub fn warn(user: &str, secs_left: u64) {
    eprintln!("warning {user}: {secs_left}s left");
    notify(
        user,
        true,
        "Time is almost up",
        &format!(
            "{} of computer time left. Save your work.",
            text_left(secs_left)
        ),
    );
}

/// Time was added after a warning: replace the warning, which would
/// otherwise stay on screen.
pub fn more_time(user: &str, secs_left: u64) {
    notify(
        user,
        false,
        "More time",
        &format!("You have {} of computer time left.", text_left(secs_left)),
    );
}

/// A parent ended the time early.
pub fn ended(user: &str) {
    eprintln!("a parent ended {user}'s time");
    notify(
        user,
        true,
        "A parent ended your computer time",
        "The screen locks in a few seconds. Save your work: you will be logged out a minute after that.",
    );
}

/// Lock every session of the user. Unlocking goes through PAM again,
/// so the child has to ask a parent for more time.
pub fn lock(user: &str) {
    let sessions = sessions(user);
    if sessions.is_empty() {
        eprintln!("time is up for {user} (not logged in)");
        return;
    }
    eprintln!("time is up for {user}: locking");
    for s in sessions {
        run(Command::new("loginctl").args(["lock-session", &s]));
    }
}

/// End all of the user's sessions after the grace period.
pub fn terminate(user: &str) {
    if sessions(user).is_empty() {
        return;
    }
    eprintln!("grace period over for {user}: logging out");
    // Another child may be at the screen while this one's session is in the
    // background (Switch User). When the background session ends, GDM opens
    // a new login screen and switches to it, so put the one in front back.
    let front = active_session("seat0").filter(|s| !sessions(user).contains(s));
    run(Command::new("loginctl").args(["terminate-user", user]));
    if let Some(front) = front {
        std::thread::spawn(move || keep_in_front(&front));
    }
}

fn session_prop(id: &str, prop: &str) -> Option<String> {
    Command::new("loginctl")
        .args(["show-session", id, "-p", prop, "--value"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn active_session(seat: &str) -> Option<String> {
    Command::new("loginctl")
        .args(["show-seat", seat, "-p", "ActiveSession", "--value"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// For a few seconds after a logout, switch the seat back to `front` if a
/// login screen took it. Stops if `front` itself goes away.
fn keep_in_front(front: &str) {
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if session_prop(front, "State").is_none_or(|s| s == "closing") {
            return;
        }
        let Some(now) = active_session("seat0") else {
            continue;
        };
        if now != front && session_prop(&now, "Class").as_deref() == Some("greeter") {
            eprintln!("a login screen took the screen from session {front}: switching back");
            run(Command::new("loginctl").args(["activate", front]));
        }
    }
}
