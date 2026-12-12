# Linux Family Safety: design

Status: agreed for step 1 (2026-12-09). Comments and pull requests welcome.

**Decisions so far**
- Hold the login with the PAM gate (Option A in section 4). Option B stays only as a fallback if the spike finds a blocker.
- Keep "Linux Family Safety" as the project name.
- Children can ask for more time from the desktop (step 2).

## 1. Goal

Give Linux parents a simple, self-hosted way to decide **when and for how long** a child can use a computer.

The first version does one thing well:

1. The child enters their password at the Ubuntu login screen.
2. Instead of opening the desktop, the computer shows *"Waiting for a parent to approve…"*.
3. A parent gets a notification on their phone, Linux PC or a web page, and picks a time:
   **15 min, 30 min, 1 hour, 2 hours, 3 hours, or custom**, or denies the request.
4. The desktop opens. The child sees how much time is left and gets warnings at 5 minutes and 1 minute.
5. When time runs out the session is locked, then logged out. Parents can add time at any point.

Everything runs on the home network. No account and no cloud service is needed.

### Non-goals for v1

- Web filtering, app blocking, activity reports (good candidates for later).
- Distros other than Ubuntu Desktop (should mostly work on other systemd + GDM distros, but untested).
- Stopping a determined child with physical access who boots from a USB stick. We document how to raise the bar (firmware and GRUB passwords) but do not try to defeat it.

## 2. Target platform

- Child PC: **Ubuntu 26.04 LTS** (GNOME 50, Wayland only, GDM). Ubuntu 24.04 LTS as a secondary target.
- Parent hub: any always-on Linux machine on the home network, `amd64` or `arm64`: a mini PC running Ubuntu Server/Desktop, a Raspberry Pi, a NAS that runs containers, or even the parent's own PC.
- Parent clients: any modern browser. The web app is installable (PWA) on Android, iOS and Linux desktops.

## 3. Components

```
 ┌──────────── Child PC (Ubuntu) ─────────────┐          ┌──── Parent hub (mini PC / Pi) ────┐
 │                                            │          │                                   │
 │  GDM ──PAM──► pam_lfs.so ──unix socket──┐  │          │  lfs-hub (Rust, axum, SQLite)     │
 │                                         ▼  │  HTTPS   │   • REST + WebSocket API          │
 │  logind ◄──D-Bus──  lfs-agent (root) ◄─────┼─(mTLS)──►│   • serves the parent web app     │
 │                         ▲                  │          │   • sends push notifications      │
 │  lfs-helper (user) ─────┘ time left,       │          │   • mDNS: _lfs._tcp               │
 │                       ask for more         │          └──────────────▲────────────────────┘
 └────────────────────────────────────────────┘                         │ HTTPS
                                                         Phone / Linux PC / browser (PWA)
```

All code is Rust, in one Cargo workspace:

| Crate | Runs on | What it does |
|---|---|---|
| `lfs-proto` | shared | Message types and API definitions shared by agent and hub. |
| `pam-lfs` | child | PAM module (`cdylib`). Asks the agent whether this user may log in, and waits for the answer while the login screen shows a message. |
| `lfs-agent` | child | systemd service running as root. Talks to the hub, keeps the timers, warns, locks and ends sessions through logind. |
| `lfs-helper` | child | Small helper started in the child's desktop session. Shows the time left as a top-bar icon (StatusNotifierItem, shown by Ubuntu's AppIndicator support) and lets the child ask a parent for 15 min, 30 min or 1 hour more. It runs as the child and talks to the agent over a second socket, `/run/lfs/user.sock`, which anyone may open: the agent identifies the caller from the socket's peer credentials and only answers about that user. Enforcement never depends on it. |
| `lfs-net` | shared | Pairing (SPAKE2) and the small HTTPS client the agent uses to reach the hub. |
| `lfs-hub` | hub | Web server and database. Holds families, children, devices, requests and grants. Serves the parent web app. |

Suggested libraries: `tokio`, `axum`, `sqlx` (SQLite), `zbus` (D-Bus/logind), `pamsm` (PAM module), `rustls`, `mdns-sd`, `serde`.

The parent web app is server-rendered HTML (askama templates) with a few lines of plain JavaScript that refresh the dashboard, so the whole project stays in Rust and is easy for newcomers. No assets come from the internet. It can grow into a richer front end later if needed.

Time belongs to the **child**, not the computer: the hub keeps one running grant per child, used on whichever computer they log in to. Computers wait for an answer with long polling (`GET …/requests/{id}?wait=20`), and check the list of running grants every 10 seconds, so *+time* and *End now* reach them within 10 seconds. If the hub can't be reached at login, the child is told so and a parent can still approve on the computer (`sudo lfs-agent approve`); offline codes come in step 3. See [hub.md](hub.md).

## 4. Holding the login: the key decision

Two options were considered; Option A is chosen. Step 1's spike proves it on a real Ubuntu 26.04 VM (see [spike-login-gate.md](spike-login-gate.md)).

### Option A (chosen): PAM gate before the session starts

Add `pam_lfs.so` to the **account** stack of the services a child can log in through (`gdm-password`, `login`, `sshd`). After the password is checked, the module:

1. Skips users who are not managed children (parents and admins log in normally).
2. If the child already has an active grant, returns success at once.
3. Otherwise asks `lfs-agent` over `/run/lfs/agent.sock` to raise a request, then sends `PAM_TEXT_INFO` messages ("Waiting for a parent to approve…") and blocks until the agent answers *approved*, *denied* or *timed out*.

The line goes **before** `@include common-account`, with `pam_unix` account checks just ahead of it. On Ubuntu desktops `common-account` ends with `account sufficient pam_localuser.so`, which ends the stack for every local user, so a line after the include is never reached (found in the spike).

How long to wait is bounded by the login programs, not by us: the GNOME login screen goes idle and drops the login after **5 minutes**, and text-console `login` after **60 seconds** (`LOGIN_TIMEOUT`). The module stops just before each (270 s and 55 s) and tells the child that no parent answered.

Why preferred: the desktop never starts, so there is nothing for the child to get around. Text consoles and SSH are covered by the same module.

Risks to check in the spike:
- How long GDM tolerates a blocking PAM call, and whether it shows each info message.
- Whether the GDM greeter lets the child cancel and retry cleanly.
- Behaviour on the lock screen (GNOME's unlock also goes through `gdm-password`, so re-unlocking during a grant must not raise a new request).

### Option B (fallback): lock overlay inside the session

Let the session start, then `lfs-agent` immediately locks it through logind (`LockSession`) and keeps it locked until approval. Simpler to build but weaker: it depends on the GNOME lock screen and there is a short window before the lock.

## 5. Enforcing time

- The agent counts time with the **monotonic clock**, and checks it against hub time, so changing the system clock during a session does nothing (only root can change it anyway).
- Grants are also saved in `/var/lib/lfs-agent/grants.json` (root only) with their end as clock time, so a restart of the agent or the computer neither loses approved time nor adds any: time keeps running while the computer is off. The hub's list corrects hub grants within 10 seconds of starting.
- After a restart, a child who is still logged in without time is locked and logged out after the grace period, as if the time had just run out.
- At T-5 min and T-1 min: a desktop notification; the top-bar icon always shows the time left.
- At T-0: logind `LockSession`, then `TerminateSession` after a grace period (default 60 s, configurable) so unsaved work can be saved if the parent extends time.
- If the child logs out and back in during a grant, the remaining time carries over.
- The agent, its config and socket are root-owned. The child account must be a standard (non-admin) user; the installer checks this.

## 6. Hub, pairing and security

- **Discovery:** the hub announces `_lfs-hub._tcp` over mDNS. `lfs-agent pair` finds it, or takes `--hub ADDRESS`.
- **HTTPS on the LAN:** on first start the hub creates its own certificate authority (CA). On every start (and daily) it issues an HTTPS certificate for the fixed name `lfs-hub`, its host name and its current addresses. Parents install the CA once from `http://hub:8080/` (the only thing plain HTTP serves).
- **Pairing:** a parent presses *Get a pairing code* on the Computers page (6 digits, valid 10 minutes, one at a time). On the child PC an admin runs `sudo lfs-agent pair` and types it. Both sides run **SPAKE2** with the code as the password, and the hub proves with the shared key which CA it uses. So a wrong code or a fake hub is refused, and an eavesdropper can't test codes offline. Every attempt uses up a try (5 per code). The hub then gives the agent a random 256-bit key.
- **Afterwards:** the agent only trusts the hub's CA, and checks the name `lfs-hub` whatever address it uses. It sends its key as a bearer token. The hub stores keys hashed, and removing a computer revokes its key. (This replaces the client certificates first planned: same protection with much less code.)
- **Parent login:** a passphrase per parent (Argon2id), `Secure`, `HttpOnly`, `SameSite=Strict` cookies, lockout after 5 wrong passphrases, a same-origin check on every form post, and a strict Content Security Policy.

## 7. Notifications to parents

- **In the web app:** the dashboard refreshes every few seconds while it is open.
- **Phone / desktop push (chosen, step 3):** standard Web Push from the hub, through the browser's own push service. It needs internet, but the payload is end-to-end encrypted for each subscription (RFC 8291, aes128gcm) and signed with a VAPID key the hub makes on first start (RFC 8292). TTL is 5 minutes with `Urgency: high`. Subscriptions are stored per parent; `404`/`410` from the push service deletes one.
- The service worker shows the request with **Give N min** and **Not now** actions that call the hub directly with the parent's session cookie, so the common answer is one tap. Tapping the body opens the dashboard for any other amount. iPhone needs the hub added to the Home Screen (iOS 16.4+), and every platform needs the hub's CA trusted, because service workers require a trusted HTTPS origin.
- A self-hosted ntfy server was considered for fully local notifications and left out of v1: it needs an extra app on each phone, and iPhone ntfy still relays through Apple's push service.

## 8. When the hub is unreachable

Configurable per child on the hub (step 3), cached on each computer:
- **Parent code (default):** a TOTP secret per computer (RFC 6238), made by the hub and shown as a QR code for any authenticator app; the computer fetches it over its authenticated link. At login the PAM module asks for the code (`Reply::AskCode`, answered with `Request::Code` on the same connection). A right code gives the child's minutes as a local grant, reported to the hub later. Codes work once (the used time step is remembered); 5 wrong codes stop entry for 5 minutes.
- **Daily allowance:** N minutes once a day per computer without a code, then as above.
- **Block:** no login until the hub is back.
- `sudo lfs-agent approve` on the computer always works.

## 8a. Hardening (step 3)

- PAM gate on `gdm-*`, `login` and `su` (`su-l` includes `su`); SSH refused for the children's group; GDM automatic/timed login turned off for children.
- GRUB: `superusers` with a PBKDF2 password, recovery entries off (`GRUB_DISABLE_RECOVERY`), and normal entries `--unrestricted` through a copy of `10_linux` (`09_lfs_linux`), with the original made non-executable. Not editing the distro's conffile means a GRUB upgrade can't make normal boot need the password; the installer also refuses to leave a first entry that needs it. The password is stored root-only on the computer and sent once to the hub.
- The agent reports logged-in children every sync and says when it stops (SIGTERM). The hub alerts parents once when a computer in use goes quiet for 90 s.
- Clock: grants run on the monotonic clock; saved grants also store the seconds left, which caps them on restore; the daily allowance needs the clock to be no earlier than when it was last given; the hub shows clock drift.

## 9. Repository layout

```
crates/
  lfs-proto/
  pam-lfs/
  lfs-agent/
  lfs-helper/
  lfs-net/
  lfs-hub/
packaging/      build-deb.sh, child/ and hub/ (debian/, systemd units, lfs-setup)
docs/
```

## 10. Roadmap

1. **Design and spike** (this document): prove Option A on Ubuntu 26.04.
2. **First working version on the LAN:** login gate, approval with time choices, warnings, lock/logout, extend and deny, and an *Ask for more time* button for the child in `lfs-helper`.
3. **Notifications and hardening:** push to phone and desktop, bypass review (TTY, recovery mode, clock, killing processes), offline modes.
4. **Open source release (v0.1.0):** `.deb` packages for the child's computer and the hub (amd64 and arm64) built by CI, a hub tarball for other distributions, tagged releases with checksums, README, FAQ, security policy and contributor guides. A PPA and a container image for the hub are left for later.

## 11. Open questions

- After a refusal at the login screen (parent said no, or no answer), GDM replaces our message after 1.5 to 3 seconds with its own *"Sorry, password authentication didn't work"* (spike finding 7). GDM picks that text itself for any failed account check of `gdm-password` (only `PAM_ACCT_EXPIRED` gets a different one, about an account time limit), so no return code avoids it. Step 2 part 3 keeps the child at a question instead: after *"A parent said not now."* or *"No answer from a parent yet."* the module asks *"Press Enter to ask again"* (`ask_again=3` on `gdm-password` only), which sends a new request. Confirmed on Ubuntu 26.04 in the [two-VM test](two-vm-results.md). Once the asks are used up, the module still doesn't fail straight away: it holds at *"No more asks for now. Ask again later."* with the prompt *"Press Escape to go back"* (short enough for the field, step 3 VM check finding 4), and Escape returns to the user list without GDM's message.
- A GNOME login screen that has gone idle once blanks again **30 s** after the next input, whatever `idle-delay` says (GNOME treats it like a screensaver that was woken; see [gnome-shell#4485](https://gitlab.gnome.org/GNOME/gnome-shell/-/issues/4485)). A waiting child may see a black screen; any key shows the waiting message again, which refreshes every 15 s. The request is not lost. Step 3's phone notifications make the wait shorter.

- Daily limits and schedules ("max 2 hours on school days, never after 21:00") on top of per-login approval: step 3 or later.
