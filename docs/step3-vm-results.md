# Step 3 VM check results

Run of the 23 tests in [step3-vm-check.md](step3-vm-check.md) on 2026-12-11 (VM clocks, UTC), on the same two VMs as the [two-VM test](two-vm-results.md), against `main` at `37ae8da` (*Merge pull request #9 … hub/harden*). Screenshots and logs are in [`step3-vm-results/`](step3-vm-results/). The boot menu password, the parent-code key and its QR code are blacked out or removed in all of them.

## Summary

**Parent codes and the hardening work in the VMs.** With the hub stopped, the login screen asks for a parent code. Wrong, reused and fresh codes behave as described, and so do the 5-code lockout and all three per-child rules. Local approval reaches the hub when it comes back. `su`, text consoles and SSH are closed to the child, and so is the boot menu. *Not reporting* and the clock warning appear and clear as expected, and changing the clock doesn't change the time left. The redrawn menu works too, and so does *"Ask again later"* after the last Not now, which no longer gets GDM's *"Sorry"* message.

**Problems found:**
- On a computer installing step 3 for the first time, the installer stops silently halfway, at the boot-menu password ([finding 1](#1-the-first-install-stops-silently-at-the-boot-menu-password)).
- The *ended* notification is sent, but the screen locks 50 ms later, so the child never sees it ([finding 2](#2-the-child-never-sees-the-ended-notification)). This is the one failed check.
- **+15 min** shows a *More time* notification only if a low-time warning came first ([finding 3](#3-more-time-only-appears-after-a-warning)).
- The *"Ask again later…"* prompt is cut off in the password field ([finding 4](#4-ask-again-later-is-cut-off)).

| # | Test | Result |
|---|---|---|
| 1 | Hub up, kid logs in, hub approves 15 min | ✅ Pass. Request on the hub 0.5 s after Enter; kid logged in with 14m51s |
| 2 | Hub stopped, kid logs in | ✅ Pass. *"Can't reach the Family Safety hub. A parent can give you a code from their authenticator app."* with the field *Parent code (or press Enter to wait)* 📸 |
| 3 | Code `000000` | ✅ Pass. *"That code didn't work. Check it and try again."* and the field again 📸 |
| 4 | Code from `oathtool` | ✅ Pass. Logged in, 59m51s left. The icon reads `1h00` rather than `60m`: the label format for an hour or more |
| 5 | Same code again within 30 s, then a fresh one | ✅ Pass. Same code 19 s later, in the same 30 s window: *"That code didn't work…"*. The next window's code got in (59m53s) |
| 6 | Empty Enter, `sudo lfs-agent approve kid 15` | ✅ Pass. *"Waiting for a parent to approve on this computer…"*, then logged in with 14m52s |
| 7 | 5 wrong codes, then log in again | ✅ Pass. After the 5th: *"Too many wrong codes. Try again in 5 minutes."* (field: *Press Enter to ask again*). Logging in again shows no code field and waits: *"Can't reach the Family Safety hub. Too many wrong codes: try a code again in 5 minutes, or a parent can approve on this computer."* 📸 |
| 8 | Hub started again | ✅ Pass. *Kid: 15 min left* under **Time left** **11 s** after the hub started (`Study PC reports 14 min approved on the computer for kid`). **End now** locked kid's session. The kid time for this test came from a local approve right after test 7 (see *Setup*) |
| 9 | *Give time once a day* with 20 min, hub stopped, two logins | ✅ Pass. 1st login: in with no code, `20m` (`kid: 20 min for today`). 2nd login asked for a code. Right after test 7, it first showed the remaining lockout (*"try a code again in 3 minutes"*); after the 5 minutes it showed the code field |
| 10 | *Don't let them log in*, hub stopped | ✅ Pass. *"Can't reach the Family Safety hub. Try again later."* with *Press Enter to ask again*. Set back to *Ask for a parent code* afterwards |
| 11 | Ctrl+Alt+F3, log in as kid | ✅ Pass. `Waiting for a parent to approve…`, request on the hub, approve → `Approved: you have 15 minutes.` and a shell |
| 12 | `su - kid` from the admin account | ✅ Pass. `Waiting for a parent to approve…` (agent: `kid is waiting for approval (su-l)`, hub got the request). Ctrl+C ended `su` with SIGINT; agent `kid stopped waiting`, hub request `Cancelled` |
| 13 | SSH as kid, then as the admin | ✅ Pass. Kid refused **even with the right password**: sshd logs *"User kid … not allowed because a group is listed in DenyGroups"*. The admin logs in as before |
| 14 | GRUB menu | ✅ Pass. Entries: *Ubuntu*, *Advanced options for Ubuntu*, two *Memory test* entries, *UEFI Firmware Settings*. **No recovery mode** (0 in `grub.cfg`). *Advanced options* asks *Enter username:*; kid's name and password are refused and GRUB goes back to the menu 📸. Needed a test-only setting to show the menu (see *Setup*) |
| 15 | `e` on the first entry | ✅ Pass. *Enter username:*; `parent` and the printed password open the editor. Esc goes back to the menu without changes |
| 16 | First entry starts normally | ✅ Pass. Straight to the kernel, no prompt (the entry is `--unrestricted`) |
| 17 | Hub **Computers** | ✅ Pass. **Parent code** and **Boot password** buttons. The boot password page shows `User name: parent` and the same password the installer printed (compared byte for byte) |
| 18 | Network cut for 2 minutes with kid logged in | ✅ Pass. **Not reporting** 86 s after the cut: *"Study PC stopped reporting 2 min ago, while Kid was using it."* 📸 The VM kept counting down (`29m` → `28m`, agent `hub unreachable`). Card gone **2 s** after the link came back |
| 19 | Kid logged in, normal shutdown | ✅ Pass. No **Not reporting** card in 2.5 minutes of checks every 5 s |
| 20 | Clock 10 minutes fast | ✅ Pass. *"Its clock is 10 min fast. Parent codes and time may be wrong there."* after 10 s; gone 10 s after `set-ntp true`. Kid's time didn't change: 24m22s left, matching the real time since the 30 min approval |
| 21 | Not now 4 times (first ask + 3 asks again) | ✅ Pass. After the last: *"A parent said not now."* with *"Ask again later. Press Escape to go b…"* in the field. **No GDM "Sorry" message**: 10 frames from 3 to 33 s after are pixel-identical in the message area 📸. ⚠️ The text is cut off ([finding 4](#4-ask-again-later-is-cut-off)) |
| 22 | Menu open while the hub approves 15 min | ✅ Pass. The open menu went from *"15 minutes left / Asked for 15 minutes more. Waiting for a parent…"* to *"30 minutes left / A parent gave you more time."* within about 3 s, without reopening, and *Ask for more time* became active again |
| 23 | **+15 min**, then **End now** | ❌ **Partly fails.** With 15 minutes left, +15 gave **no notification** (only the label changed, after 12 s). After a *"Time is almost up"* warning, +15 showed *More time: "You have 16 minutes of computer time left."* about 6 s later 📸 ([finding 3](#3-more-time-only-appears-after-a-warning)). End now: *"A parent ended your computer time"* **is sent** (seen with `dbus-monitor`) but the screen locks 50 ms later, and it never appears on screen or on the lock screen ([finding 2](#2-the-child-never-sees-the-ended-notification)) |

**Unit tests** (in the child VM, Ubuntu's `rustc 1.93.1`, `cargo test --release` for the whole workspace): **100 of 100 pass** ([`tests.txt`](step3-vm-results/tests.txt)). Last run's finding 1 is fixed: `cargo build --release` now builds everything, the hub included, with Ubuntu's Rust ([`build.txt`](step3-vm-results/build.txt)).

**Last run's finding 6 is fixed:** time approved on the computer while the hub was down showed under **Time left** 11 s after the hub came back, and **End now** worked for it (test 8).

## Setup

- **Host and method:** as in the [two-VM test](two-vm-results.md#setup): libvirt/KVM, `virsh screenshot` and `send-key`, QMP pointer events for clicks, SSH as the admin user `parent`, hub pages read with `curl` and screenshotted with headless Chrome. No sudo on the host.
- **Code:** `main` at `37ae8da`, copied into the child VM with `git archive`, because the repository is private and the VM can't `git pull` it. `cargo build --release` there built all crates in 2m40s.
- **Hub VM:** the new `lfs-hub` binary and `packaging/hub/install.sh` copied over, then `sudo ./install.sh`. Data kept: the parent, kid and the pairing with *Study PC* were still there.
- **Child VM:** `sudo ./spike/install.sh --child kid` over the step 2 install (no uninstall). The first run stopped early ([finding 1](#1-the-first-install-stops-silently-at-the-boot-menu-password)). A second run completed; its output, run a third time to capture it, says `su: done`, *SSH: children are refused* and *Boot menu: password set, recovery mode removed* ([`install-child.txt`](step3-vm-results/install-child.txt), password removed). It stayed paired, so no new pairing was needed.
- **`oathtool`:** installed in the **hub VM** (`apt install oathtool`) rather than on the host with `sudo pacman`, to keep sudo off the host. Codes came from `oathtool --totp -b <key>` there. Both VMs keep their clocks in sync with NTP.
- **Parent code page** 📸 [`setup-parent-code.png`](step3-vm-results/setup-parent-code.png), with the QR code and key blacked out.
- **Logging out between code tests:** kid keeps the time a code gave, so logging in again would go straight in without asking. Before each new login in tests 5–7 and 9, kid was logged out with `loginctl terminate-user kid` and its time cleared with `sudo lfs-agent revoke kid`. The guide could say this.
- **Kid's time for test 8:** clearing the time for test 7 left none from tests 4–6. After test 7's lockout, the waiting login (*"…or a parent can approve on this computer"*) was approved with `sudo lfs-agent approve kid 15`, so test 8 checks the same thing with that time.
- **Boot menu (tests 14–16):** the cloud image sets `GRUB_TIMEOUT=0` with a hidden menu, and Esc or Shift sent through `virsh` almost never caught it. Holding Shift down through QMP during a reboot showed the menu once (no recovery entries in it), but the menu then stopped taking keys. For the tests, a file `/etc/default/grub.d/99-test-menu.cfg` (`GRUB_TIMEOUT_STYLE=menu`, `GRUB_TIMEOUT=30`) made the menu show; `update-grub` kept the Family Safety password, entries and `--unrestricted` first entry. The file was removed and `update-grub` run again after test 16; `grub.cfg` is back to `timeout_style=hidden`, `timeout=0`.
- **`virsh reboot`** does nothing in this VM (no ACPI response); reboots were done with `sudo systemctl reboot` inside it. `domif-setlink` on `vnet3` cut and restored the network in test 18.
- Idle sleep on the host was inhibited (`systemd-inhibit --what=idle`) during the long waits, after last run's suspend.

## Findings

### 1. The first install stops silently at the boot-menu password

On a computer without `/etc/lfs/recovery-password` (every computer installing step 3 for the first time) `spike/install.sh` stops right after *"Guest sessions: Ubuntu's login screen has none"*. It prints no error, no *Boot menu* line, no *Done*, and doesn't print the password. The exit status is **141** (SIGPIPE).

The cause is the line that makes the password:

```bash
( umask 077; tr -dc 'a-z0-9' </dev/urandom | head -c 16 | sed '…' > "$pwfile" )
```

With `set -o pipefail`, `head` exits after 16 bytes, `tr` is killed by SIGPIPE, the subshell fails, and `set -e` ends the script. Reproduced on its own in the VM:

```
$ bash -c 'set -euo pipefail; ( tr -dc "a-z0-9" </dev/urandom | head -c 16 > /tmp/x ); echo reached'; echo exit=$?
exit=141
```

The password file is written before the script dies, so a **second run works** (it skips that line). A parent who doesn't notice is left with:
- the boot menu unprotected (no GRUB password, recovery mode still there), although the SSH and `su` changes are in;
- `lfs-agent` **not restarted**, so the old agent keeps running after the new binary was copied in. Here it was step 2's agent, with no parent codes and no status reports until the second run.

A fix is to let every command in the pipe read all of its input, for example `head -c 512 /dev/urandom | tr -dc 'a-z0-9' | cut -c1-16`, and check that the result is 16 characters long. `openssl rand -hex 8` would also work.

### 2. The child never sees the ended notification

On **End now**, the agent sends *"A parent ended your computer time / The screen locks now. Save your work: you will be logged out in a minute."*. `dbus-monitor` in kid's session shows the `Notify` call reaching GNOME Shell, but the lock follows straight away:

```
21:35:23.232  runuser … session opened for user kid     (notify-send)
21:35:23.254  runuser … session closed for user kid
21:35:23.265  time is up for kid: locking
```

In a capture at about 20 frames a second, the desktop went black 0.63 s after **End now** was pressed, with the earlier *More time* banner still showing. The *ended* banner never appeared ([`23b-end-now-0.6s-before-lock.png`](step3-vm-results/23b-end-now-0.6s-before-lock.png), [`23b-end-now-0.6s-locked.png`](step3-vm-results/23b-end-now-0.6s-locked.png)). The lock screen doesn't list it either ([`23c-lock-screen-after-end-now.png`](step3-vm-results/23c-lock-screen-after-end-now.png)). So from the child's side, End now still locks the screen without saying why, as in the last run.

A few seconds between the notification and the lock would let the child read it and save, which is what the text says. Another option is to show the reason on the lock screen's unlock prompt (through PAM, like *"A parent said not now."*).

### 3. More time only appears after a warning

`enforce::more_time` is only called when time is added after a *"Time is almost up"* warning (`state.rs`: `g.warned == 0 && self.warned_users.remove(user)`), so that it replaces a warning that would otherwise stay up. With 15 minutes left, **+15 min** changed the label (`15m` → `30m` after 12 s) and showed nothing. With 1 minute left, after the warning, the *More time* banner replaced it about 6 s after the press ([`23a-more-time-notification.png`](step3-vm-results/23a-more-time-notification.png)).

If this is intended, test 23 should say so. If the child should always be told, send *More time* whenever a parent adds time from the hub.

### 4. "Ask again later" is cut off

After the last **Not now**, the password field shows *"Ask again later. Press Escape to go b…"*: the GDM entry is too narrow for the full text ([`21a-last-notnow.png`](step3-vm-results/21a-last-notnow.png)). A shorter prompt in the field (for example *"Press Escape to go back"*) with *"Ask again later."* in the message line above would fit.

## Logs

- [`lfs-agent.log`](step3-vm-results/lfs-agent.log): `journalctl -u lfs-agent` on the child VM from the install to the end, across the reboots of tests 14–16 and 19. Its five `notify-send … failed: … ServiceUnknown` lines (21:02–21:05) come from the test steps, not the product. Between tests, kid was logged out and its time ended or revoked in the same moment, so the agent tried to notify a session that was already closing.
- [`lfs-hub.log`](step3-vm-results/lfs-hub.log): `journalctl -u lfs-hub` on the hub VM for the same period.
- [`install-child.txt`](step3-vm-results/install-child.txt), [`install-hub.txt`](step3-vm-results/install-hub.txt), [`build.txt`](step3-vm-results/build.txt), [`tests.txt`](step3-vm-results/tests.txt).
- [`t12-su.txt`](step3-vm-results/t12-su.txt): the `su - kid` session through a pty, password replaced. [`t13-ssh.txt`](step3-vm-results/t13-ssh.txt): SSH as kid with its password, and sshd's log.

## Clean up

Nothing removed. Both VMs are kept, with the step 3 install and the boot password in place; `sudo ./spike/uninstall.sh` in the child VM takes them off. Kid is set back to *Ask for a parent code* (60 min). `oathtool` stays installed in the hub VM.
