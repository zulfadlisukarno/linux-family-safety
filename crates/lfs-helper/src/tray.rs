//! The top-bar icon (a StatusNotifierItem, shown by Ubuntu's AppIndicator
//! support in GNOME, and natively by KDE and most other desktops).

use crate::{call, text};
use ksni::blocking::TrayMethods;
use ksni::menu::{StandardItem, SubMenu};
use ksni::{MenuItem, ToolTip};
use lfs_proto::{AskStatus, UserReply, UserRequest, ASK_CHOICES_MIN};
use std::process::{Command, ExitCode};
use std::sync::mpsc;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(5);

struct TimeTray {
    /// Time left, if any is running.
    left: Option<u64>,
    ask: AskStatus,
    /// Set when the agent can't be reached or refused a request.
    problem: Option<String>,
    asks: mpsc::Sender<u32>,
}

impl ksni::Tray for TimeTray {
    fn id(&self) -> String {
        "linux-family-safety".into()
    }
    fn title(&self) -> String {
        "Family Safety".into()
    }
    fn icon_name(&self) -> String {
        "preferences-system-time-symbolic".into()
    }
    fn icon_accessible_desc(&self) -> String {
        self.headline()
    }
    fn x_ayatana_label(&self) -> String {
        self.left.map(text::short).unwrap_or_default()
    }
    fn x_ayatana_label_guide(&self) -> String {
        "0h00".into()
    }
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Family Safety".into(),
            description: self.headline(),
            ..Default::default()
        }
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = vec![StandardItem {
            label: self.headline(),
            enabled: false,
            ..Default::default()
        }
        .into()];
        // Always the same items, only their labels change: GNOME's AppIndicator
        // support doesn't reliably redraw a menu whose items come and go.
        let status = self
            .problem
            .clone()
            .or_else(|| text::ask_line(self.ask))
            .unwrap_or_else(|| "Need more? Ask a parent below.".into());
        items.push(
            StandardItem {
                label: status,
                enabled: false,
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        let waiting = matches!(self.ask, AskStatus::Waiting { .. });
        items.push(
            SubMenu {
                label: "Ask for more time".into(),
                enabled: !waiting,
                submenu: ASK_CHOICES_MIN
                    .iter()
                    .map(|&m| {
                        StandardItem {
                            label: text::choice(m),
                            activate: Box::new(move |t: &mut Self| {
                                // Show "waiting" at once; the agent confirms on the next poll.
                                t.ask = AskStatus::Waiting { minutes: m };
                                let _ = t.asks.send(m);
                            }),
                            ..Default::default()
                        }
                        .into()
                    })
                    .collect(),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

impl TimeTray {
    fn headline(&self) -> String {
        match self.left {
            Some(s) => format!("{} left", text::long(s)),
            None => "No time running".into(),
        }
    }
}

fn notify(title: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args([
            "--app-name=Family Safety",
            "--icon=preferences-system-time",
            title,
            body,
        ])
        .status();
}

pub fn run(socket: String) -> ExitCode {
    // Started at login for everyone: quietly stop for accounts we don't manage.
    let first = call(&socket, &UserRequest::MyTime);
    if matches!(first, Ok(UserReply::Unmanaged)) {
        return ExitCode::SUCCESS;
    }
    let (tx, rx) = mpsc::channel();
    let handle = match (TimeTray {
        left: None,
        ask: AskStatus::None,
        problem: None,
        asks: tx,
    })
    .assume_sni_available(true)
    .spawn()
    {
        Ok(h) => h,
        Err(e) => {
            eprintln!("lfs-helper: cannot show the icon: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut last_ask = AskStatus::None;
    let mut reply = first;
    loop {
        let problem = match &reply {
            Ok(UserReply::Time {
                remaining_secs,
                ask,
            }) => {
                if let Some((title, body)) = text::on_change(last_ask, *ask, *remaining_secs) {
                    notify(&title, &body);
                }
                last_ask = *ask;
                let (left, ask) = (*remaining_secs, *ask);
                handle.update(|t| {
                    t.left = left;
                    t.ask = ask;
                });
                None
            }
            Ok(UserReply::Unmanaged) => return ExitCode::SUCCESS,
            Ok(UserReply::Error { message }) => Some(message.clone()),
            // Keep showing what we knew; the next poll tries again.
            Err(_) => Some("Family Safety isn't running on this computer.".to_owned()),
        };
        handle.update(|t| t.problem = problem);
        if handle.is_closed() {
            return ExitCode::FAILURE;
        }
        reply = match rx.recv_timeout(POLL) {
            Ok(minutes) => {
                match call(&socket, &UserRequest::AskMore { minutes }) {
                    // For example "You already asked": say so, then show the real state.
                    Ok(UserReply::Error { message }) => notify("Family Safety", &message),
                    Err(e) => notify("Family Safety", &format!("Couldn't ask: {e}")),
                    Ok(_) => {}
                }
                call(&socket, &UserRequest::MyTime)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => call(&socket, &UserRequest::MyTime),
            Err(mpsc::RecvTimeoutError::Disconnected) => return ExitCode::FAILURE,
        };
    }
}
