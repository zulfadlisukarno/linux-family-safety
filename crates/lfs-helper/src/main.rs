//! Linux Family Safety helper, run in the child's desktop session.
//!
//! Shows the time left in the top bar and lets the child ask a parent for
//! more. It talks to the agent over its user socket; the agent only answers
//! about the user the helper runs as, so the helper needs no privileges.
//!
//! Usage:
//!   lfs-helper                 show the top-bar icon (started at login)
//!   lfs-helper status          print the time left
//!   lfs-helper ask MINUTES     ask for more time and wait for the answer
//!   [--socket PATH]

mod text;
mod tray;

use lfs_proto::{read_line, write_line, AskStatus, UserReply, UserRequest};
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

/// Ask the agent one thing.
pub fn call(socket: &str, req: &UserRequest) -> io::Result<UserReply> {
    let s = UnixStream::connect(socket)?;
    // Asking for more time may wait for the hub (up to ~10 s).
    s.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut w = s.try_clone()?;
    write_line(&mut w, req)?;
    read_line(&mut BufReader::new(s))?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no reply"))
}

fn usage() -> ExitCode {
    eprintln!("usage: lfs-helper [status | ask MINUTES] [--socket PATH]");
    ExitCode::from(2)
}

fn print_time(reply: &UserReply) {
    if let UserReply::Time {
        remaining_secs,
        ask,
    } = reply
    {
        match remaining_secs {
            Some(s) => println!("{} left", text::long(*s)),
            None => println!("No time running"),
        }
        if let Some(line) = text::ask_line(*ask) {
            println!("{line}");
        }
    }
}

fn main() -> ExitCode {
    let mut socket = lfs_proto::DEFAULT_USER_SOCKET.to_owned();
    let mut positional = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => match args.next() {
                Some(v) => socket = v,
                None => return usage(),
            },
            _ if a.starts_with("--") => return usage(),
            _ => positional.push(a),
        }
    }
    match positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => tray::run(socket),
        ["status"] => match call(&socket, &UserRequest::MyTime) {
            Ok(UserReply::Unmanaged) => {
                println!("Family Safety doesn't manage this account.");
                ExitCode::SUCCESS
            }
            Ok(r @ UserReply::Time { .. }) => {
                print_time(&r);
                ExitCode::SUCCESS
            }
            Ok(UserReply::Error { message }) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("Family Safety isn't running on this computer ({e}).");
                ExitCode::FAILURE
            }
        },
        ["ask", minutes] => {
            let Ok(minutes) = minutes.parse() else {
                return usage();
            };
            match call(&socket, &UserRequest::AskMore { minutes }) {
                Ok(UserReply::Time { .. }) => {}
                Ok(UserReply::Unmanaged) => {
                    println!("Family Safety doesn't manage this account.");
                    return ExitCode::SUCCESS;
                }
                Ok(UserReply::Error { message }) => {
                    eprintln!("{message}");
                    return ExitCode::FAILURE;
                }
                Err(e) => {
                    eprintln!("Family Safety isn't running on this computer ({e}).");
                    return ExitCode::FAILURE;
                }
            }
            println!(
                "Asked for {} more. Waiting for a parent…",
                text::choice(minutes)
            );
            loop {
                thread::sleep(Duration::from_secs(2));
                match call(&socket, &UserRequest::MyTime) {
                    Ok(r @ UserReply::Time { ask, .. }) => {
                        if !matches!(ask, AskStatus::Waiting { .. }) {
                            print_time(&r);
                            return if ask == AskStatus::Approved {
                                ExitCode::SUCCESS
                            } else {
                                ExitCode::FAILURE
                            };
                        }
                    }
                    Ok(_) => return ExitCode::FAILURE,
                    Err(e) => {
                        eprintln!("lost the agent: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
        _ => usage(),
    }
}
