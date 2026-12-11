//! Messages shared by the PAM module, the agent and (later) the hub.
//!
//! The PAM module and the agent talk over a Unix socket using one JSON
//! object per line. The client sends one [`Request`]; the agent answers
//! with one or more [`Reply`] lines. For a [`Request::Login`] that needs a
//! parent, the agent first sends [`Reply::Pending`] and later a final
//! [`Reply::Granted`], [`Reply::Denied`] or [`Reply::TimedOut`].

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read, Write};

/// Default path of the agent's socket.
pub const DEFAULT_SOCKET: &str = "/run/lfs/agent.sock";

/// Default path of the socket for the helper on the child's desktop.
/// Anyone may connect; the agent tells callers apart by their user id.
pub const DEFAULT_USER_SOCKET: &str = "/run/lfs/user.sock";

/// Choices a child has when asking for more time, in minutes.
pub const ASK_CHOICES_MIN: [u32; 3] = [15, 30, 60];

/// Members of this group are managed children.
pub const DEFAULT_CHILD_GROUP: &str = "lfs-children";

/// Time choices offered to parents, in minutes.
pub const TIME_CHOICES_MIN: [u32; 5] = [15, 30, 60, 120, 180];

/// Longest grant a parent can give in one go (24 hours).
pub const MAX_GRANT_MIN: u32 = 24 * 60;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Sent by the PAM module after the password was accepted.
    Login {
        user: String,
        service: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tty: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rhost: Option<String>,
    },
    /// Parent approves (or extends) time for a child.
    Approve { user: String, minutes: u32 },
    /// Parent denies the waiting request for a child.
    Deny { user: String },
    /// Parent ends a child's time now (lock, then log out after the grace period).
    Revoke { user: String },
    /// Show waiting requests and active grants.
    Status,
    /// Sent by the PAM module after [`Reply::AskCode`], on the same
    /// connection: the parent code the child typed. Empty means "no code,
    /// wait for a parent on this computer".
    Code { code: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Reply {
    /// The user is not a managed child: let the login continue normally.
    Unmanaged,
    /// The child may log in; time left on the current grant.
    Granted {
        remaining_secs: u64,
    },
    /// A parent has been asked; wait for a further line.
    Pending {
        message: String,
    },
    /// A parent said no.
    Denied {
        message: String,
        /// The child may ask again straight away (a parent said "not now"),
        /// as opposed to a refusal that asking again won't change.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        can_ask_again: bool,
    },
    /// The hub can't be reached: ask the child for a parent code, then send
    /// [`Request::Code`] on the same connection. Another line follows.
    AskCode {
        message: String,
    },
    /// Nobody answered in time.
    TimedOut,
    /// Generic success for parent commands.
    Ok,
    Status {
        pending: Vec<PendingInfo>,
        grants: Vec<GrantInfo>,
    },
    Error {
        message: String,
    },
}

/// What the helper on the child's desktop may ask, about the calling user only.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum UserRequest {
    /// Time left, and how the last "ask for more time" went.
    MyTime,
    /// Ask a parent for more time.
    AskMore { minutes: u32 },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UserReply {
    /// The caller is not a managed child.
    Unmanaged,
    Time {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remaining_secs: Option<u64>,
        ask: AskStatus,
    },
    Error {
        message: String,
    },
}

/// How the child's latest request for more time is going.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AskStatus {
    #[default]
    None,
    Waiting {
        minutes: u32,
    },
    Approved,
    Denied,
    NoAnswer,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PendingInfo {
    pub user: String,
    pub service: String,
    pub waiting_secs: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct GrantInfo {
    pub user: String,
    pub remaining_secs: u64,
}

/// Write one message as a JSON line and flush.
pub fn write_line<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let mut buf = serde_json::to_vec(msg).map_err(io::Error::other)?;
    buf.push(b'\n');
    w.write_all(&buf)?;
    w.flush()
}

/// Read one JSON line. Returns `Ok(None)` at end of stream.
pub fn read_line<R: BufRead, T: for<'de> Deserialize<'de>>(r: &mut R) -> io::Result<Option<T>> {
    let mut line = String::new();
    // Cap the line length so a bad peer cannot make us allocate without limit.
    let n = r.by_ref().take(64 * 1024).read_line(&mut line)?;
    if n == 0 {
        return Ok(None);
    }
    serde_json::from_str(line.trim_end())
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// A valid Linux user name as Ubuntu's `adduser` accepts it by default.
pub fn is_valid_username(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c == '_')
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// `getpwnam_r(3)` and `getgrnam_r(3)` may report "no such entry" as an error,
/// depending on the NSS modules (Ubuntu desktops use `sss`, which returns ENOENT).
fn not_found_is_none<T>(e: nix::errno::Errno) -> io::Result<Option<T>> {
    use nix::errno::Errno;
    match e {
        Errno::ENOENT | Errno::ESRCH | Errno::EBADF | Errno::EPERM => Ok(None),
        e => Err(io::Error::from(e)),
    }
}

/// Is `user` a member of `group` (as primary or supplementary group)?
/// Returns `Ok(false)` when the user or the group does not exist.
pub fn is_member(user: &str, group: &str) -> io::Result<bool> {
    use nix::unistd::{getgrouplist, Group, User};
    use std::ffi::CString;

    let Some(g) = Group::from_name(group).or_else(not_found_is_none)? else {
        return Ok(false);
    };
    let Some(u) = User::from_name(user).or_else(not_found_is_none)? else {
        return Ok(false);
    };
    if u.gid == g.gid {
        return Ok(true);
    }
    let cuser = CString::new(user).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let groups = getgrouplist(&cuser, u.gid).map_err(io::Error::from)?;
    Ok(groups.contains(&g.gid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn request_round_trip() {
        let req = Request::Login {
            user: "kid".into(),
            service: "gdm-password".into(),
            tty: None,
            rhost: None,
        };
        let mut buf = Vec::new();
        write_line(&mut buf, &req).unwrap();
        assert_eq!(
            String::from_utf8(buf.clone()).unwrap(),
            "{\"op\":\"login\",\"user\":\"kid\",\"service\":\"gdm-password\"}\n"
        );
        let back: Request = read_line(&mut Cursor::new(buf)).unwrap().unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn reply_round_trip() {
        let r = Reply::Granted {
            remaining_secs: 900,
        };
        let mut buf = Vec::new();
        write_line(&mut buf, &r).unwrap();
        let back: Reply = read_line(&mut Cursor::new(buf)).unwrap().unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn user_messages() {
        let r = UserReply::Time {
            remaining_secs: Some(60),
            ask: AskStatus::Waiting { minutes: 30 },
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"status":"time","remaining_secs":60,"ask":{"state":"waiting","minutes":30}}"#
        );
        let q: UserRequest = serde_json::from_str(r#"{"op":"ask_more","minutes":15}"#).unwrap();
        assert_eq!(q, UserRequest::AskMore { minutes: 15 });
    }

    #[test]
    fn code_messages() {
        let r = Reply::AskCode {
            message: "m".into(),
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"status":"ask_code","message":"m"}"#
        );
        let q: Request = serde_json::from_str(r#"{"op":"code","code":"123456"}"#).unwrap();
        assert_eq!(
            q,
            Request::Code {
                code: "123456".into()
            }
        );
    }

    #[test]
    fn end_of_stream_is_none() {
        let r: Option<Reply> = read_line(&mut Cursor::new(Vec::new())).unwrap();
        assert!(r.is_none());
    }

    #[test]
    fn usernames() {
        assert!(is_valid_username("kid"));
        assert!(is_valid_username("ali_2"));
        assert!(!is_valid_username(""));
        assert!(!is_valid_username("Kid"));
        assert!(!is_valid_username("2kid"));
        assert!(!is_valid_username("a b"));
        assert!(!is_valid_username("<script>"));
    }

    #[test]
    fn missing_group_is_not_member() {
        assert!(!is_member("root", "no-such-group-lfs-test").unwrap());
        assert!(!is_member("no-such-user-lfs-test", "root").unwrap());
        assert!(is_member("root", "root").unwrap());
    }
}
