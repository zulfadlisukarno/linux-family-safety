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

/// Notification ids per user, so a new warning replaces the previous one
/// instead of queuing behind it (GNOME keeps critical notifications up).
static NOTIFICATION_IDS: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

/// Show a notification in the child's desktop session.
pub fn warn(user: &str, secs_left: u64) {
    if sessions(user).is_empty() {
        return; // not logged in here
    }
    eprintln!("warning {user}: {secs_left}s left");
    let Ok(Some(u)) = nix::unistd::User::from_name(user) else {
        return;
    };
    let bus = format!("unix:path=/run/user/{}/bus", u.uid);
    let body = format!(
        "{} of computer time left. Save your work.",
        text_left(secs_left)
    );
    let mut ids = NOTIFICATION_IDS.lock().unwrap_or_else(|p| p.into_inner());
    let ids = ids.get_or_insert_with(HashMap::new);
    let mut cmd = Command::new("runuser");
    cmd.args(["-u", user, "--", "env"])
        .arg(format!("DBUS_SESSION_BUS_ADDRESS={bus}"))
        .args([
            "notify-send",
            "--urgency=critical",
            "--app-name=Family Safety",
            "--print-id",
        ]);
    if let Some(id) = ids.get(user) {
        cmd.arg(format!("--replace-id={id}"));
    }
    cmd.args(["Time is almost up", &body]);
    match cmd.output() {
        Ok(o) if o.status.success() => {
            if let Ok(id) = String::from_utf8_lossy(&o.stdout).trim().parse() {
                ids.insert(user.to_owned(), id);
            }
        }
        Ok(o) => eprintln!(
            "{cmd:?} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => eprintln!("{cmd:?} failed: {e}"),
    }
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
    run(Command::new("loginctl").args(["terminate-user", user]));
}
