# Two-VM test results: hub and child computer on Ubuntu 26.04

Run of the 15 tests in [two-vm-test.md](two-vm-test.md) on 2026-12-11 (VM clocks, UTC), against `main` at `c605b74` (*Merge pull request #4 … hub/part3*). Screenshots and logs are in [`two-vm-results/`](two-vm-results/). The setup code, the parent's passphrase and the session cookie don't appear in any of them.

## Summary

**Step 2 works end to end on a real GNOME desktop.** Pairing, approvals from the hub, the time icon with *Ask for more time*, End now, time kept across a reboot, enforcement after the agent restarts, the hub-down fallback, the text console and admin sign-in all did what the guide expects.

**Finding 7 is fixed while asks remain.** After **Not now** at the login screen, the greeter keeps *"A parent said not now."* with *"Press Enter to ask again"* in the password field. In 280 frames over 22 s (about 13 per second) GDM's *"Sorry, password authentication didn't work"* never appeared, and the same screen was still up 100 s later. It still appears once the three asks (`ask_again=3`) are used up ([finding 2](#2-gdms-sorry-message-still-appears-after-the-last-ask)).

**Problems found:**
- Ubuntu's Rust can't build the hub, so the guide's build step fails ([finding 1](#1-the-hub-doesnt-build-with-ubuntu-2604s-rust)).
- A greeter that has gone idle once blanks after 30 s while the child is waiting ([finding 3](#3-a-greeter-that-has-idled-once-blanks-after-30-s-while-the-child-waits)).
- mDNS finds the hub twice about half the time, and one of the two entries can't be used ([finding 4](#4-pairing-often-finds-the-hub-twice-and-one-entry-doesnt-work)).
- The hub's session cookie has no `Secure` flag, while the hub also serves plain HTTP on the same host ([finding 5](#5-the-session-cookie-has-no-secure-flag)).
- The hub doesn't see time a parent approved on the computer ([finding 6](#6-time-approved-on-the-computer-doesnt-show-on-the-hub)).

| # | Test | Result |
|---|---|---|
| 1 | Pair without `--hub`; wrong code, then the right one | ✅ Pass. Found by mDNS, fingerprint `82F7 3A2E 7492` as printed by the installer. Wrong code: *"wrong code (or that is not your hub)"*. Right code: *Paired as "Study PC"*, hub lists it, `connected to hub`. ⚠️ The hub was listed twice in 5 of 11 runs ([finding 4](#4-pairing-often-finds-the-hub-twice-and-one-entry-doesnt-work)) |
| 2 | Kid signs in, hub presses 30 min | ✅ Pass. `kid allowed` in the same millisecond as the hub's `approved` (11:05:10.287). *"Approved: you have 30 minutes."* for ~3.5 s, desktop at ~5 s |
| 3 | Top-bar icon and menu | ✅ Pass. Icon with `30m`. Menu: *30 minutes left*, *Ask for more time* › 15 minutes / 30 minutes / 1 hour. Counted down to `29m`. Opened with real mouse clicks |
| 4 | Ask 15 min, hub presses Give 15 min | ✅ Pass. Hub card *"Kid asks for 15 min more on Study PC"* with **Give 15 min** first. Notification *"More time approved / You have 44 minutes left."*, label `29m` → `44m` within 2 s |
| 5 | Ask 30, Not now, ask again | ✅ Pass. *"A parent said not now"*, then *"A parent said not now. You can ask again in a minute."* After 66 s, asking worked again |
| 6 | +15 min, then End now | ✅ Pass. Label `39m` → `54m` after 11 s. Locked 3.6 s after End now, logged out 60 s after the lock |
| 7 | **Login screen: Not now, wait, Enter, approve** | ✅ **Pass.** *"A parent said not now."* + *"Press Enter to ask again"* at 0, 5 and 10 s, and still at 100 s. **No GDM "Sorry" message.** Enter sent a new request; approval opened the desktop. ⚠️ GDM's message comes back after the 4th Not now ([finding 2](#2-gdms-sorry-message-still-appears-after-the-last-ask)) |
| 8 | No answer for 5 minutes | ✅ Pass. *"No answer from a parent yet. Try again later."* + *"Press Enter to ask again"* at **4:30.7**, no GDM message. Screen blanked at 5:00; on wake, an empty password prompt with no message. ⚠️ See [finding 3](#3-a-greeter-that-has-idled-once-blanks-after-30-s-while-the-child-waits) |
| 9 | Not now, then Escape at *Press Enter* | ✅ Pass, slightly different from the guide: Escape goes back to the **user list**, not the password prompt. No GDM message |
| 10 | Lock screen after time runs out | ✅ Pass. Lock screen shows *"Waiting for a parent to approve…"*, then *"A parent said not now."* + *"Press Enter to ask again"*. Enter + 15 min unlocked the session |
| 11 | Reboot keeps time | ✅ Pass. 162 s after approving 30 min, kid got straight in with **1638 s** left (= 1800 − 162). `restored time for 1 of 1 saved grant(s)`. `grants.json` is `600 root`, its folder `700` |
| 12 | Logged in without time | ✅ Pass. `kid is logged in without time` and lock **20.0 s** after the start, logout 61 s later |
| 13 | Hub down | ✅ Pass. *"Can't reach the Family Safety hub. A parent can approve on this computer."* Local approval opened the desktop. The ask showed as `asks +15 min`; the second local approve answered it (*"More time approved / You have 30 minutes left."*). ⚠️ The hub never learns about this time ([finding 6](#6-time-approved-on-the-computer-doesnt-show-on-the-hub)) |
| 14 | Text console, Not now | ✅ Pass. *"A parent said not now."*, blank line, `Permission denied`; no Press Enter prompt. getty reset the screen 5 s later |
| 15 | Admin signs in | ✅ Pass. No `pam_lfs` line, no `lfs-helper` process, no StatusNotifierItem in the admin session. `lfs-helper status` says *"Family Safety doesn't manage this account."* |

**Unit tests** (in the VM, Ubuntu's `rustc 1.93.1`, `cargo test --release` for `lfs-agent`, `lfs-helper`, `pam-lfs`, `lfs-proto`, `lfs-net`): **47 of 47 pass**. `lfs-hub` could not be built there ([finding 1](#1-the-hub-doesnt-build-with-ubuntu-2604s-rust)).

## Setup

- **Host:** CachyOS, libvirt/KVM (`qemu:///system`), no host sudo used. Driven the same way as the spike: `virsh screenshot`, `virsh send-key`, SSH as the admin user. Clicks on the top-bar icon were sent as QMP `input-send-event` absolute pointer events to the USB tablet.
- **Child VM `lfs-spike`:** the existing VM from the spike (Ubuntu 26.04, GNOME Shell 50.1, GDM 50.3, Wayland). `sudo ./spike/uninstall.sh` in the old checkout restored all five PAM files to the originals byte for byte. Without `--purge`, `/etc/lfs/parent.key` stays behind (harmless). The repo is private and the VM has no GitHub credentials, so `main` was copied in with `git archive` (as in the spike retest). Then `cargo build --release -p lfs-agent -p lfs-helper -p pam-lfs` and `sudo ./spike/install.sh --child kid`.
  - The installer put `account requisite pam_unix.so` and `account required pam_lfs.so ask_again=3` above `@include common-account` in `gdm-password` (`timeout=55` for `login`). `/etc/xdg/autostart/lfs-helper.desktop` and `/usr/local/bin/lfs-helper` exist ([install-child.txt](two-vm-results/install-child.txt)).
  - **AppIndicator:** `ubuntu-appindicators@ubuntu.com` is enabled for kid out of the box (package `gnome-shell-ubuntu-extensions`, part of `ubuntu-desktop-minimal`). No extra dependency needed.
- **Hub VM `lfs-hub`:** `resolute-server-cloudimg-amd64.img` imported with `virt-install --import --cloud-init`, 1 GB RAM, 1 vCPU, 10 GB disk, UEFI, `default` NAT network (192.168.122.59). The hub binary is `lfs-hub-x86_64` from CI run 48766152318 on `c605b74`, because it couldn't be built in the child VM. `sudo ./install.sh` printed the links, the setup code and fingerprint `82F7 3A2E 7492` ([install-hub.txt](two-vm-results/install-hub.txt)). The hub used ~2 MB of memory.
- **Hub setup** with `curl`: `POST /setup` (parent *Zul* / `zul`), `POST /children` (*Kid* / `kid`). Every later "press" is the form POST from `/live`. The dashboard screenshot (`04a-hub-card.png`) is from headless Google Chrome with a throwaway profile, pinned to the hub's certificate.
- **Host suspend:** KDE's power management suspended the host for 7 hours in the middle of the first attempt at test 8. That attempt was discarded and test 8 was rerun. From test 8 on, each test ran under `systemd-inhibit --what=idle` on the host. One useful side effect: after the wake-up the agent logged `hub unreachable (sync): Network is unreachable`, then `hub reachable again` 10 s later, with no help.

## Findings

### 1. The hub doesn't build with Ubuntu 26.04's Rust

The guide says to build the hub in the child VM with `cargo build --release -p lfs-hub`. With Ubuntu's `rustc 1.93.1` (the toolchain the spike used) it fails:

```
error: rustc 1.93.1 is not supported by the following packages:
  sqlx@0.9.1 requires rustc 1.94.0
  sqlx-core@0.9.1 requires rustc 1.94.0
  …
```

The child-side crates (`lfs-agent`, `lfs-helper`, `pam-lfs`) build and test fine with 1.93.1, but only when the hub is left out: a plain `cargo build --release` in the workspace fails the same way. CI doesn't catch this because it uses `dtolnay/rust-toolchain@stable`. Options: pin `sqlx` to a release that supports 1.93 (and declare `rust-version` in `Cargo.toml` so CI checks it), or have the guide and `docs/hub.md` say to use rustup or the CI download. The test went ahead with the CI download, which the guide allows.

### 2. GDM's "Sorry" message still appears after the last ask

With `ask_again=3`, the fourth **Not now** in one sign-in ends the PAM conversation. About 2 s later GDM replaces *"A parent said not now."* with **"Sorry, password authentication didn't work. Please try again."** The field still shows the *"Press Enter to ask again"* placeholder at that moment. At ~5 s the greeter is back to an empty password prompt ([07g-4th-notnow-t0](two-vm-results/07g-4th-notnow-t0.png), [-t2-gdm-sorry](two-vm-results/07g-4th-notnow-t2-gdm-sorry.png), [-t5](two-vm-results/07g-4th-notnow-t5.png)). Finding 7 is therefore fixed only while asks remain. Three asks will usually be enough, but the last refusal still reads as "wrong password". Ideas: raise `ask_again`, or after the last refusal hold the conversation with an info prompt such as *"Ask again later"* that ends on Enter or Escape, so GDM never has to report the failure itself.

### 3. A greeter that has idled once blanks after 30 s while the child waits

On a fresh greeter (just after a logout) the waiting message stays visible until GDM's 5-minute idle, as the guide expects. But once the greeter has gone idle and been woken, the next sign-in blanks the screen **29.6 s** after Enter, while the request is still waiting ([08f-idled-greeter-t00](two-vm-results/08f-idled-greeter-t00.png) → [-t30-blank](two-vm-results/08f-idled-greeter-t30-blank.png)). The request isn't lost: the hub kept the card, and approving it opened the desktop. On wake the greeter showed *"Still waiting for a parent to approve… (1:00)"* at 1:17, because the line only refreshes every 30 s. This looks like gnome-settings-daemon blanking sooner after an idle wake. A child sitting in front of a black screen will press keys or give up. It's worth knowing before step 3 relies on the child waiting at the login screen, though it's outside our code. The installer could set a longer greeter `idle-delay` in GDM's dconf defaults, which spike finding 2 already listed as an option.

### 4. Pairing often finds the hub twice, and one entry doesn't work

In 5 of 11 runs of `sudo lfs-agent pair`, discovery listed the hub twice:

```
Looking for the Family Safety hub on your network…
  1. Family Safety on lfs-hub ([fe80::5054:ff:fe8d:4bd0]:8443)
  2. Family Safety on lfs-hub (192.168.122.59:8443)
Which one?
```

Choosing **1** fails with `could not connect to [fe80::5054:ff:fe8d:4bd0]:8443: Invalid argument (os error 22)`: a link-local address needs a scope (`%enp1s0`). In the other runs only the IPv4 address resolved within the 4 s window, so the output was *"Found Family Safety on lfs-hub (192.168.122.59:8443)"*. It works when the parent picks the right line, but the parent has to guess, and the first prompt can catch a typed pairing code (that happened in this run; see [t01-pair-first.txt](two-vm-results/t01-pair-first.txt)). Suggested fix in `pair::discover`: group results by instance name rather than address, prefer IPv4, and drop or scope IPv6 link-local addresses.

### 5. The session cookie has no `Secure` flag

The hub sets `lfs_session=…; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000`, with no `Secure`. `auth.rs` still says *"Part 2 adds HTTPS; then the cookie also gets `Secure`."* The hub also listens on plain HTTP on port 8080 of the same host, and browsers don't separate cookies by port. A signed-in parent who opens `http://<hub>:8080/` therefore sends the session token in cleartext on the home network, and the guide tells parents to open exactly that page to install the certificate. `SameSite=Strict` doesn't stop it for typed or bookmarked URLs. `clear_cookie()` already has `Secure`, so the fix is one word in `session_cookie()`. No code was changed in this run.

### 6. Time approved on the computer doesn't show on the hub

In test 13, `sudo lfs-agent approve kid 15` gave kid 30 minutes while the hub was down. When the hub came back, the agent logged `hub reachable again` and kept the time (28m 38s, then 27m 58s a minute later), but the hub's Home page said *"Nobody is using time right now."* A parent looking at the hub can't see that the child is on the computer, and has no **End now** button for that time. Ending it took `sudo lfs-agent revoke kid` on the computer. This may be acceptable for a fallback, but the design should decide it: either report local grants to the hub when it comes back, or say in `docs/hub.md` that local approvals don't show there.

### 7. Smaller observations

- **`/ca.crt` is DER.** The guide's `curl --cacert ca.crt` fails with *"error adding trust anchors"* because the download is DER (right for phones). The guide should add `openssl x509 -inform der -in ca.crt -out ca.pem`, or the hub could also offer a PEM download.
- **The icon menu keeps the last answer forever.** After an answer, a line such as *"A parent gave you more time."* or *"A parent said not now."* stays in the menu until the next ask, even many minutes later.
- **The 1-minute warning outlives new time.** After the lock-screen approval in test 10, the critical *"Time is almost up / 1 minute of computer time left"* notification was still on the desktop with 15 minutes left.
- **End now gives no reason.** The session locks with no notification, so the child doesn't know a parent ended the time.
- **"Press Enter to ask again" stays during the new wait.** After Enter, the field keeps that placeholder while *"Waiting for a parent to approve…"* shows below it ([07b](two-vm-results/07b-asked-again-waiting.png)).
- **Not now on the text console** is readable for about 5 s before getty clears the screen (the spike retest saw 2.5 s for the timeout).
- **Labels round up.** The label and menu show `30m` / *30 minutes left* with 29:31 left. Fine, but the guide's example says `29m`.
- **Just after pairing**, the Computers page says *"not connected yet"* for a few seconds until the agent's first sync (7 s here).

## Logs

- [`lfs-agent.log`](two-vm-results/lfs-agent.log): `journalctl -u lfs-agent` from the install to the end (three boots: the one tests 1–10 ran in, test 11's reboot, and after it).
- [`gdm.log`](two-vm-results/gdm.log): child VM journal filtered for `pam_lfs`, `gdm`, `getty@tty3` and `login[`.
- [`lfs-hub.log`](two-vm-results/lfs-hub.log): `journalctl -u lfs-hub` (setup code removed).
- [`install-child.txt`](two-vm-results/install-child.txt), [`install-hub.txt`](two-vm-results/install-hub.txt) (setup code removed), [`build.txt`](two-vm-results/build.txt) (failed full build, child build, unit tests).
- Command output per test: `t01-*.txt`, `t03-menu.txt` (D-Bus menu), `t11.txt`–`t15.txt`.
- Screenshots `NN…png`, named after the test. `07d-notnow-t00/t05/t10` are the 📸 for test 7. `08c-t431-no-answer` and `08d-t500-blank` are the frames where test 8's screen changed: a capture ran from 4:22 to 5:12, and these were the only changes. `08f-*` are for finding 3.

## Clean up

Both VMs are kept running for step 3: `lfs-spike` (paired as *Study PC*, agent from `c605b74`) and `lfs-hub` (192.168.122.59, parent `zul`, child `kid`).
