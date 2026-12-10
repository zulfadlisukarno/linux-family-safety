# Spike results: login gate on Ubuntu 26.04

Run of the 13 tests in [spike-login-gate.md](spike-login-gate.md) on 2026-12-09, against commit `5ccdc2b` (branch `spike/login-gate`). Screenshots and logs are in [`spike-results/`](spike-results/).

## Summary

**Option A works on Ubuntu 26.04 / GNOME 50 / GDM 50.3, but not as installed today.** On a stock 26.04 desktop, `install.sh` puts `pam_lfs` where PAM never reaches it, so a child logs straight in without approval (test 2). Once the module is moved one line earlier, the gate does what the design asks: it holds GDM, the lock screen and the text console, shows its messages, handles approve/deny/cancel, warns, locks, logs out, survives a reboot and fails closed.

Two time limits outside our control are shorter than the module's 10-minute wait: **the GDM greeter gives up after 5 minutes** and **text-console `login` after 60 seconds**.

| # | Test | Result |
|---|---|---|
| 1 | Admin signs in | ✅ Pass |
| 2 | Kid signs in → waiting message, request on parent page | ❌ **Fail as installed** (kid gets the desktop with no request). ✅ Pass after moving the PAM line ([finding 1](#1-blocker-pam_lfs-is-never-reached-on-a-stock-2604-desktop)) |
| 3 | Waiting message updates; does GDM give up before 10 min? | ⚠️ Updates every 30 s as designed, but **the greeter resets at 5:00** with no message ([finding 2](#2-the-greeter-gives-up-after-5-minutes)) |
| 4 | Approve 15 min → desktop opens | ✅ Pass. PAM returns 1 ms after approval; the desktop appears about 5–9 s later because the greeter keeps *"Approved: you have 15 minutes."* on screen first |
| 5 | Lock and unlock during a grant → no new request | ✅ Pass (`kid allowed, 865s left`) |
| 6 | "Not now" → *"A parent said not now."*, back to password | ✅ Pass (needed the earlier grant cleared first, see [test plan notes](#notes-on-the-test-plan)) |
| 7 | Cancel while waiting → request disappears | ✅ Pass, gone from the parent page within 1 s |
| 8 | Custom 6 min → warnings at 5 and 1 min, lock at 6 min | ✅ Pass with an issue: both warnings fire on time and the lock lands at exactly 6:00, but **the 1-minute notification is hidden behind the 5-minute one** ([finding 4](#4-the-1-minute-warning-is-hidden-behind-the-5-minute-one)) |
| 9 | Unlock after time-up → waits; no answer → logged out ~1 min after lock | ✅ Pass (logged out at lock + 60 s exactly) |
| 10 | At lock, parent adds 15 min → unlocks, not logged out | ✅ Pass |
| 11 | Text console (Ctrl+Alt+F3) waits for approval too | ⚠️ Pass if the parent answers within a minute. **`login` gives up after 60 s** ([finding 3](#3-text-console-login-gives-up-after-60-seconds)) |
| 12 | Agent stopped → kid refused, admin fine | ✅ Pass (*"Family Safety is not running on this computer. Please ask a parent."*) |
| 13 | Reboot → agent ready before the login screen | ✅ Pass (agent listening 170 ms before `gdm.service` started) |

Unit tests (`cargo test --release` in the VM): 26 of 27 pass. `lfs-proto`'s `missing_group_is_not_member` fails ([finding 6](#6-is_member-errors-for-unknown-users-when-sss-is-in-nsswitch)).

## Test setup

- **Host:** CachyOS, libvirt/KVM (`qemu:///system`), no host sudo used.
- **VM `lfs-spike`:** 4 GB RAM, 4 vCPUs, 25 GB virtio disk, UEFI, Spice + virtio GPU, NAT network (`default`).
- **Ubuntu 26.04 LTS** from the official `resolute-server-cloudimg-amd64.img`, imported with `virt-install --import --cloud-init`, then `ubuntu-desktop-minimal` installed with apt. Result: GNOME Shell / mutter 50.1, GDM 50.3, Wayland, kernel 7.0.0-14. This is not the desktop ISO installer, but the PAM stack is the same one a desktop ISO install gets: `libpam-sss`, the package behind finding 1, is a dependency of `gdm3` itself. The Firefox snap was left out (its download stalled at ~30 kB/s and the tests don't need it).
- **Build:** inside the VM with Ubuntu's `rustc 1.93.1` / `cargo`, `cargo build --release`, then `sudo ./spike/install.sh --child kid`. `kid` was created beforehand with `adduser --disabled-password` + `chpasswd` so the installer would not prompt.
- **Driving the VM:** `virsh screenshot` to see the screen and `virsh send-key` to type; SSH as the admin user for logs and `loginctl`. "Pressing" a button on the parent page means sending the same form POST the button sends (`/approve` with `minutes=` or `custom=`, `/deny`).

## Findings

### 1. Blocker: `pam_lfs` is never reached on a stock 26.04 desktop

`/etc/pam.d/common-account` on Ubuntu 26.04 desktop contains (from `libpam-sss`'s `pam-auth-update` profile, `/usr/share/pam-configs/sss`):

```
account [success=1 new_authtok_reqd=done default=ignore] pam_unix.so
account requisite   pam_deny.so
account required    pam_permit.so
account sufficient  pam_localuser.so
account [default=bad success=ok user_unknown=ignore] pam_sss.so
```

For any local user `pam_localuser` succeeds, and `sufficient` means `success=done`, which **ends the whole account stack, including the file that did the `@include`**. `install.sh` adds `account required pam_lfs.so` *after* `@include common-account`, so it never runs: no log line from `pam_lfs`, no request at the agent, and kid gets a desktop. This affects every service the installer patches (`gdm-password`, `login`, …) and the lock screen. `libpam-sss` is a dependency of `gdm3`, so any 26.04 desktop is affected, not only this VM.

Workaround used for the rest of the run (VM only, repo unchanged): put the line just **before** `@include common-account` in the five patched files. Everything after test 2 was run with that change.

Suggested fix for `install.sh`: insert before `@include common-account` (`sed -i "/^@include common-account/i …"`). The catch is that `pam_lfs` then runs before `pam_unix`'s account checks (expired account or password), so an expired child account would ask a parent before being refused. Alternatives worth weighing: a `pam-auth-update` profile that puts `pam_lfs` at the top of `common-account` for every service, or a jump that skips `pam_localuser`. Either way, the installer should check afterwards that the module is actually reached; a dry run with `pamtester` or a check for `done`/`sufficient` lines ahead of it would have caught this.

### 2. The greeter gives up after 5 minutes

The "Still waiting… (m:ss)" message updates every 30 s as designed (screenshots at 1:00 and 4:31). At exactly **5:00** the greeter goes idle (`org.gnome.desktop.session idle-delay` = 300 for the greeter user), blanks the screen and drops the conversation. When woken, it shows an empty password prompt with no message, and the request has disappeared from the parent page (`kid stopped waiting` in the agent log). The module's own 10-minute timeout and its *"No answer from a parent yet"* message are never reached.

Options: set the module's default `timeout` under 300 s (e.g. 270 s) so the child gets a clear message; raise the greeter's `idle-delay` in GDM's dconf defaults during install; or keep a long wait but tell the child plainly that it timed out. The design doc's "10 minutes" should match whichever is chosen.

### 3. Text-console `login` gives up after 60 seconds

`login(1)` enforces `LOGIN_TIMEOUT 60` from `/etc/login.defs`. With an approval at 34 s, test 11 passed and the console showed the full sequence (*Waiting… / Still waiting… (0:30) / Approved: you have 15 minutes.*). With no answer, `getty@tty3` was restarted 58 s after the request; the screen went back to a bare `login:` prompt with no explanation. Options: raise `LOGIN_TIMEOUT` during install, or use a shorter module timeout for the `login` service (e.g. `timeout=55`) so the child sees a message.

### 4. The 1-minute warning is hidden behind the 5-minute one

Both warnings are sent on time (agent log: `299s left` at t=60 s, `59s left` at t=300 s). But they are `--urgency=critical`, and GNOME keeps a critical notification on screen until it is dismissed. Screenshots at t=302 s and t=340 s still show *"5 minutes of computer time left"*; *"1 minute"* only appeared after the lock and unlock. A child who ignores the first warning never sees the second one before the lock. Fix: have the second notification replace the first (`notify-send --replace-id` / the same notification id over D-Bus in step 2), or send the 5-minute warning at normal urgency.

### 5. Smaller observations

- **Lock call on the manager session fails (cosmetic):** `loginctl lock-session <id>` is also called on kid's `manager`-class session and logs `Session does not support lock screen.` The real session locks fine. `enforce::sessions` should only pick sessions with `Class=user`.
- **Approved → desktop takes 5–9 s, not 1–2 s:** PAM returns success 1 ms after the parent approves and the session opens 10 ms later; the rest is the greeter holding the *"Approved…"* message on screen. Probably fine, but worth adjusting the expectation in the test plan, or dropping the message on the greeter.
- **Grants carry over logout:** logging out and back in during a grant was let straight in (`kid allowed, 806s left`), as the design says.
- **Idle blanking interacts with the timer:** in the first run of test 8 nobody touched the VM, GNOME blanked and auto-locked the session at 5 minutes, and the agent's own lock at 6:00 couldn't be told apart from it. The test was repeated with a key tap every 45 s (results above). Nothing to fix, but a real child at a desk won't hit this.

### 6. `is_member` errors for unknown users when `sss` is in nsswitch

`nsswitch.conf` on 26.04 desktop is `passwd: files systemd sss`. Looking up a user that doesn't exist then returns `ENOENT` instead of "not found", so `is_member("no-such-user…", "root")` returns `Err(NotFound)` and the unit test panics. In the PAM module that path is already fail-closed (treated as a child) and only affects users that don't exist, so no login is affected. The fix is to treat `ENOENT` (and `ESRCH`/`EBADF`/`EPERM`, which `getpwnam_r(3)` lists as "not found" in practice) as `Ok(None)`.

## Notes on the test plan

- **Test 6** says "log out, sign in as kid again" right after test 4's 15-minute grant. With the grant still running, kid is let straight in (that's the carry-over behaviour), so there's nothing to say "Not now" to. For the run, the agent was restarted to clear the in-memory grant before tests 6 and 11 (`sudo systemctl restart lfs-agent`). The plan should say to wait for the grant to end or restart the agent, or the agent should get a `revoke` command.
- **Test 8** should tell the tester to keep using the desktop, or GNOME's own 5-minute idle lock gets in the way.
- **Test 3** and **test 11** should note the 5-minute and 60-second limits above until they are dealt with.

## Logs

- [`spike-results/lfs-agent.log`](spike-results/lfs-agent.log): `journalctl -u lfs-agent` from install to the end of the run (three boots).
- [`spike-results/gdm.log`](spike-results/gdm.log): journal filtered for `pam_lfs`, `gdm-password`, `gdm3`, `login` and `getty@tty3`.
- Screenshots: `NN-…png`, named after the test number (and seconds into the test where that matters).

## Follow-up fixes (on this branch)

| Finding | Fix |
|---|---|
| 1. Module never reached | `install.sh` now inserts `account requisite pam_unix.so` and then `pam_lfs.so` **before** `@include common-account`, and checks afterwards that nothing able to end the stack comes first (restoring the file if so). Re-running the installer replaces old lines. Reproduced and verified with `pamtester` against a copy of the 26.04 `common-account`. |
| 2. Greeter gives up at 5:00 | Module default `timeout` is now 270 s; the agent's own wait is 300 s. |
| 3. `login` gives up at 60 s | The installer passes `timeout=55` for the `login` service. |
| 4. 1-minute warning hidden | Warnings use `notify-send --print-id` / `--replace-id`, so the new one replaces the old. |
| 5. Lock on `manager` session | Only sessions with `Class=user` are locked. |
| 6. `is_member` and `sss` | ENOENT, ESRCH, EBADF and EPERM from the NSS lookup now mean "no such user or group". |
| Test plan | New `lfs-agent revoke USER` command and an **End now** button; tests 3, 4, 6, 8 and 11 updated. |

Confirmed on the VM: see [Retest](#retest-commit-64d030a) below.

## Retest (commit `64d030a`)

Run on 2026-12-09/10 (VM clock, UTC) in the same `lfs-spike` VM, which still had the hand-moved PAM lines from the first run. Screenshots, logs and command output are in [`spike-results/retest/`](spike-results/retest/).

**Install over the old setup.** The VM's repo copy was replaced with `git archive` of `64d030a`, built with `cargo build --release`, and `sudo ./spike/install.sh --child kid` was run again. With no hand edits, the installer:

- removed the old lines, including the hand-moved ones (`moved before common-account`: 0 left in `/etc/pam.d`);
- put `account requisite pam_unix.so` and then `account required pam_lfs.so` directly above `@include common-account` in all five files; `login` gets `timeout=55`;
- reported `done` for every service, left the backups in `/etc/lfs/backup/` as the untouched originals, and installed binaries identical to the new build (same SHA-256).

```
== gdm-password
6:account requisite pam_unix.so # added by linux-family-safety spike
7:account required pam_lfs.so # added by linux-family-safety spike
8:@include common-account
== login
94:account requisite pam_unix.so # added by linux-family-safety spike
95:account required pam_lfs.so timeout=55 # added by linux-family-safety spike
96:@include common-account
```

**Unit tests** (`cargo test --release` in the VM): **28 of 28 pass** (agent 13, proto 5, pam-lfs 10). `missing_group_is_not_member` now passes.

| # | Result | What was seen |
|---|---|---|
| 1 | ✅ Pass | Admin desktop at once; no `pam_lfs` lines for the admin. |
| 2 | ✅ **Pass with the stock installer** | *"Waiting for a parent to approve…"*; parent page: `kid wants to use the computer (waiting 4s, gdm-password)`. |
| 3 | ✅ Pass, see finding 7 | *"Still waiting… (m:ss)"* every 30 s. At **4:31** (agent log: 23:50:28.8 → 23:54:59.9) the greeter shows *"No answer from a parent yet. Try again later."* and the request leaves the parent page, before GDM's 5:00 idle reset (the screen blanked at 5:00 as before, after the module had already given up). About 3 s later GDM replaces the message with its own *"Sorry, password authentication didn't work. Please try again."* |
| 4 | ✅ Pass | PAM allowed 0.5 ms after the parent pressed 15 min. *"Approved: you have 15 minutes."* until ~3.6 s; desktop fading in at 4.5 s, fully up at 5.1 s. |
| 6 | ✅ Pass, see finding 7 | `sudo lfs-agent revoke kid` cleared the 14m 36s left (`Time left: (none)`); the parent page showed **End now** for the running grant. Next sign-in raised a request; **Not now** → *"A parent said not now."*, replaced ~1.5–2 s later by GDM's generic message. |
| 8 | ✅ Pass | Session kept active with a key tap every 45 s. *"5 minutes of computer time left"* at t=62 s; at t=302 s the **same banner now reads "1 minute of computer time left"** (replaced, not queued). Lock at exactly 6:00 (`LockedHint` no at t=356 s, yes at t=362 s), and no more *"Session does not support lock screen"* error. Kid logged out at lock + 60 s (00:04:44), as in test 9. |
| 11 | ✅ Pass | After `revoke`, tty3: approved at 0:38 → *Waiting… / Still waiting… (0:30) / Approved: you have 15 minutes.*, then the shell. Unanswered: *"No answer from a parent yet. Try again later."* and `Permission denied` at **0:55** (00:34:27.6), before `login`'s 60 s limit; getty reset the screen ~2.5 s later. |
| 12 | ✅ Pass | Agent stopped: kid gets *"Family Safety is not running on this computer. Please ask a parent."*; admin signs in; agent started again. |

### 7. New: GDM covers our message with "Sorry, password authentication didn't work"

Whenever the account stage refuses kid at the greeter, GDM shows the module's message first and then, about 1.5–3 s later, replaces it with its own *"Sorry, password authentication didn't work. Please try again."* Seen after **Not now** (test 6) and after the **timeout** (test 3). It was already happening in the first run (screenshot `06c-deny4.png` from 07:58, not noticed then), so it isn't caused by the fixes. A child will read it as "wrong password". Not yet tried: holding the conversation a few seconds after sending the error message before returning (GDM keeps each message up for a minimum time, which is why *"Approved…"* stays ~3.6 s), or returning a different PAM code. The text-console path is fine: it prints the module's message and then `Permission denied`.

### Smaller observations from the retest

- On the text console the timeout prints a redundant *"Still waiting for a parent to approve… (0:55)"* line just before *"No answer from a parent yet"*: the last 30-second refresh tick lands at the same moment as the timeout.
- The timeout message on the text console is on screen for only ~2.5 s before getty clears it.
- `revoke` for a child with no sessions logs `time is up for kid: locking` (nothing to lock, harmless).

### Retest logs

- [`retest/install.txt`](spike-results/retest/install.txt): installer output and the resulting PAM lines (parent key removed).
- [`retest/cargo-test.txt`](spike-results/retest/cargo-test.txt): `cargo build` / `cargo test --release` summary.
- [`retest/lfs-agent.log`](spike-results/retest/lfs-agent.log), [`retest/gdm.log`](spike-results/retest/gdm.log): journal from 23:49 (re-install) to the end of the retest, filtered as before.
- Screenshots `rNN-…png`: `r03-t271` (timeout message) and `r03-t274` (GDM's replacement), `r04-a03`/`r04-a09` (approved → desktop), `r06-d01`/`r06-d04` (Not now → GDM's replacement), `r08-t062`/`r08-t302` (warning replaced), `r11-u58` (tty timeout), and one each for tests 1, 2, 11 and 12.
