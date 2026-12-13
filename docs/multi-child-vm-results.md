# Several children on one computer: results

Run on 2026-12-13 (VM clocks, UTC) against v0.1.0, following [multi-child-vm-check.md](multi-child-vm-check.md) on `docs/multi-child-check` at `fb7c84f`. Packages: the 0.1.0 `.deb`s already installed by the [release check](release-vm-results.md) (`linux-family-safety 0.1.0` on `lfs-spike`, `lfs-hub 0.1.0` on `lfs-hub`), paired as *Study PC*. Nothing was rebuilt or reinstalled.

Screenshots and command output are in [`multi-child-vm-results/`](multi-child-vm-results/). The screenshots show passwords only as dots. No password, hub passphrase, parent-code key or parent code appears in any file.

## Summary

**14 of 15 tests pass. Test 7 fails on one point:** when a child's time runs out while she is in the background, GDM switches the screen away from the child in front.

Three children on one computer are approved, timed, warned, ended and restored separately. The hub always named the right child, and no request, time or notification ever went to the wrong one. Background time counts down while another child is in front. Parent codes, single use and the per-child rules for when the hub is away all work per child, and the hub gets all three local grants back when it returns.

**Findings:**
- When the agent logs out a child whose session is in the background, GDM opens a new login screen and switches to it. The child in front lands on the user list and has to type her password again. Her session and time are untouched, and she can log back in ([finding 1](#1-logging-out-a-background-child-sends-the-child-in-front-to-the-login-screen)). This was reproduced a second time.
- An asked-for extension leaves **two** notifications in the child's list, *More time approved* from the helper and *More time* from the agent ([finding 2](#2-one-approved-ask-gives-two-notifications)).
- Guide nits: test 6 expects about `45m`, but the actual figure is whatever was left plus 15 (here 27 + 15 = `42m`). The guide's `adduser` and `chpasswd` lines print *BAD PASSWORD* warnings if the password contains the user name, but still set it ([setup](#setup)).

| # | Test | Result |
|---|---|---|
| 1 | Status lists three children | ✅ Pass. `Children: kid aisyah zuhaira`, still **1** `pam_lfs` line in `gdm-password` ([output](multi-child-vm-results/t01-status.txt), [add-child](multi-child-vm-results/t01-add-children.txt)) |
| 2 | Aisyah logs in, hub approves 15 min | ✅ Pass. The hub's request arrived 0.3 s after Enter: *"**Aisyah** wants to use **Study PC**"* 📸 [`02a`](multi-child-vm-results/02a-hub-waiting-aisyah.png). Desktop with `15m` in the top bar ([`02b`](multi-child-vm-results/02b-aisyah-desktop-15m.png)) |
| 3 | Switch User to zuhaira, Not now | ✅ Pass. Hub: *"Zuhaira wants to use Study PC"* and *"Aisyah: 14 min left"* under **Time left** 📸 [`03a`](multi-child-vm-results/03a-hub-zuhaira-waiting-aisyah-time-left.png). After Not now: *"A parent said not now."* with *"Press Enter to ask again"* ([`03b`](multi-child-vm-results/03b-zuhaira-waiting-then-not-now.png)). Agent log has no lock for aisyah, and `lfs-agent status` still showed `aisyah 13m 52s` |
| 4 | Ask again, approve 30 min | ✅ Pass. Zuhaira's desktop with `30m` ([`04b`](multi-child-vm-results/04b-zuhaira-desktop-30m.png)). **Time left** lists Aisyah (14 min) and Zuhaira (30 min) as separate cards 📸 [`04a`](multi-child-vm-results/04a-hub-time-left-two-children.png). `lfs-agent status`: `aisyah 13m 24s`, `zuhaira 29m 41s` ([output](multi-child-vm-results/t04-agent-status.txt)) |
| 5 | 2 min in Zuhaira's session, back to Aisyah | ✅ Pass. Unlock went straight in, desktop within 1 s, no waiting message (`pam_lfs … aisyah allowed, 664s left`) ([`05`](multi-child-vm-results/05-aisyah-unlock-straight-in.png)). Aisyah's time over exactly 2 min in the background: `13m 14s` → `11m 14s` |
| 6 | Zuhaira asks for 15 min more | ✅ Pass. Hub: *"**Zuhaira** asks for **15 min** more on **Study PC**"* with *Give 15 min* first ([`06a`](multi-child-vm-results/06a-hub-zuhaira-asks-15.png)). *"More time / You have 42 minutes of computer time left."* within 1 s of Give, top bar `27m` → `42m` 📸 [`06b`](multi-child-vm-results/06b-zuhaira-more-time-banner.png). She had 27 min, so 42 rather than the guide's "about 45". Aisyah: `10m 16s` before, `10m 06s` 10 s later. After switching to her, *No Notifications* ([`06c`](multi-child-vm-results/06c-aisyah-no-notifications.png)). ⚠️ Zuhaira's list has two notifications for this one approval ([finding 2](#2-one-approved-ask-gives-two-notifications)) |
| 7 | End now for Aisyah while Zuhaira is in front | ❌ **Fail on one point.** As expected: agent log has *"a parent ended aisyah's time"* (8 s after End now, at the next sync), *"time is up for aisyah: locking"* 10 s later, then *"grace period over for aisyah: logging out"* a minute after that, for aisyah only ([output](multi-child-vm-results/t07-agent.txt)). Zuhaira's top bar stayed at `41m` with no notification while the pointer was moving ([`07a`](multi-child-vm-results/07a-zuhaira-top-bar-after-end-now.png)). Her later notification list has nothing from this ([`10b`](multi-child-vm-results/10b-zuhaira-notifications-after-tests-7-10.png)). `loginctl` still has zuhaira and no aisyah; `zuhaira 39m 00s`. **But** at Aisyah's logout GDM switched the screen to a new login greeter, so Zuhaira's desktop was gone from the screen ([`07b`](multi-child-vm-results/07b-greeter-after-aisyah-logout.png)). Reproduced afterwards ([`07c`](multi-child-vm-results/07c-repro-zuhaira-then-greeter.png), [output](multi-child-vm-results/t07-repro.txt)); see [finding 1](#1-logging-out-a-background-child-sends-the-child-in-front-to-the-login-screen) |
| 8 | Aisyah logs in again | ✅ Pass. *"Waiting for a parent to approve…"* (hub request in 0.3 s) 📸 [`08`](multi-child-vm-results/08-aisyah-waits-not-now-escape.png). Not now gave *"A parent said not now."*; Escape went back to the user list |
| 9 | Kid on the text console (tty4) | ✅ Pass. *"Waiting for a parent to approve…"*, hub *"**Kid** wants to use Study PC"* next to *"Zuhaira: 38 min left"* ([`09a`](multi-child-vm-results/09a-hub-kid-waiting.png)). After 15 min: *"Approved: you have 15 minutes."* and the shell ([`09b`](multi-child-vm-results/09b-console-waiting-then-approved.png)). Hub then: Kid 15 min, Zuhaira 38 min. `exit` logged kid out |
| 10 | Kid 2 min on the desktop | ✅ Pass. *"Time is almost up / 1 minute of computer time left. Save your work."* at 1 min left, lock at 0, logout a minute later ([`10a`](multi-child-vm-results/10a-kid-warning-and-lock.png), [output](multi-child-vm-results/t10-agent.txt)). With 2 min there is only the 1-minute warning. Zuhaira's time carried on (`36m 57s` → `33m 57s` over 3 min). Her notification list afterwards had only test 6's two items ([`10b`](multi-child-vm-results/10b-zuhaira-notifications-after-tests-7-10.png)) |
| 11 | Hub down, Aisyah (no time) | ✅ Pass. *"Can't reach the Family Safety hub. A parent can give you a code from their authenticator app."* with *"Parent code (or press Enter to wait)"* ([`13`](multi-child-vm-results/13-code-code-daily.png), left). An `oathtool` code: *"aisyah: 60 min with a parent code (hub out of reach)"*, desktop with `59m 44s` ([`11`](multi-child-vm-results/11-aisyah-in-60m.png)). ⚠️ Before that, one wrong code: my helper typed `oathtool`'s usage text because my key file was empty. The product correctly said *"That code didn't work"* (agent: *"aisyah: wrong parent code"*). This was a test-harness error |
| 12 | Hub down, kid with the same code, then a fresh one | ✅ Pass. Same code: *"That code didn't work. Check it and try again."* (agent: *"kid: wrong parent code"*). Fresh code from the next 30 s step: *"kid: 60 min with a parent code"*, desktop with `1h00` ([`12`](multi-child-vm-results/12-kid-asked-same-code-refused-fresh-in.png)) |
| 13 | Hub down, Zuhaira (no time) | ✅ Pass. No code asked: *"zuhaira: 20 min for today (hub out of reach)"*, desktop with `20m` ([`13b`](multi-child-vm-results/13b-zuhaira-in-20m.png)). Aisyah and kid were asked for codes, Zuhaira was let in, so the rules are per child 📸 [`13`](multi-child-vm-results/13-code-code-daily.png) (Aisyah asked for a code · kid's code refused · Zuhaira straight in) ([output](multi-child-vm-results/t13-agent.txt)) |
| 14 | Start the hub | ✅ Pass. Within 10 s: *"told the hub about aisyah's / kid's / zuhaira's time approved here"* and *"hub reachable again"*. **Time left**: Aisyah 59 min, Kid 59 min, Zuhaira 20 min, matching `lfs-agent status` (58m 06s, 58m 45s, 19m 18s) 📸 [`14`](multi-child-vm-results/14-hub-three-children-time-left.png) ([output](multi-child-vm-results/t14-agent.txt)) |
| 15 | Reboot with all three having time | ✅ Pass. *"restored time for 3 of 3 saved grant(s)"*. Before: `57m 52s / 58m 31s / 19m 04s`, 31 s later after the reboot: `57m 21s / 58m 00s / 18m 33s`, each exactly 31 s less, no mix-up. The hub then showed 58 / 58 / 19 min ([before](multi-child-vm-results/t15-before.txt), [after](multi-child-vm-results/t15-after.txt)) |

The agent log for tests 2–14 is in [`agent-16-20-to-16-39.log`](multi-child-vm-results/agent-16-20-to-16-39.log).

## Setup

- **Host and method:** as in the earlier VM checks: libvirt/KVM, `virsh screenshot` and `send-key`, QMP pointer events for clicks (Switch User through the top-right menu, power, **Switch User…**), SSH as the admin user `parent`, the hub driven with `curl` and screenshotted with headless Chrome. Text on the greeter was found with `tesseract`. No sudo on the host.
- **Accounts:** `aisyah` and `zuhaira` made with the guide's commands. The passwords aren't recorded here. `chpasswd` printed *"BAD PASSWORD: The password contains the user name in some form"* for each but set them ([`t01-add-children`](multi-child-vm-results/t01-add-children.txt)). `add-child` printed *"'aisyah' now needs a parent's approval to log in."* and the hub reminder. New accounts aren't in GDM's user list until their first login, so the first logins went through **Not listed?**.
- **Hub sign-in:** the earlier sign-in had expired and the passphrase wasn't at hand. With the owner's agreement, I wrote a new Argon2id hash for parent `zul` straight into `hub.db` on `lfs-hub` and signed in with that new passphrase. The hub's TLS certificate names `lfs-hub` but not its IP, so `curl` used `--resolve lfs-hub:8443:192.168.122.59`.
- **Hub children:** Aisyah and Zuhaira added; rules Aisyah and Kid *Ask for a parent code* (60 min), Zuhaira *Give time once a day, then ask for a code*, 20 min.
- **Parent code:** the key from **Computers > Parent code** (it had changed since the release check's purge and re-pairing). Codes were made with `oathtool --totp -b` in the hub VM, because the host has no `oathtool`. Clocks of host and both VMs agreed to the second.
- **Admin access:** an SSH session with sudo took the place of the root shell on tty3 (I don't have the `parent` console password); the agent log was followed with `journalctl -fu lfs-agent` over SSH.
- **gnome-initial-setup** opens on each child's first desktop; it was closed with `pkill` so it wouldn't cover the top bar.
- **State after the run:** the finding 1 repeat (after test 15) ended Aisyah's time. Kid (about 57 min) and Zuhaira (about 17 min) still have time, Zuhaira is logged in, and the hub is running. Press **End now** for them to clear it.

## Findings

### 1. Logging out a background child sends the child in front to the login screen

In test 7 Zuhaira was in front, and Aisyah's session (locked, out of time) was in the background on another VT. When the grace minute ended the agent ran `loginctl terminate-user aisyah`. GDM's log at that moment:

```
16:41:27.852 lfs-agent: grace period over for aisyah: logging out
16:41:27.924 gdm3: Gdm: Freeing conversation 'gdm-password' with active job
16:41:27.962 systemd-logind: New session 'c3' of user 'gdm-greeter' with class 'greeter' and type 'wayland'.
```

`loginctl show-seat seat0 -p ActiveSession` went from Zuhaira's session `11` to the new greeter `c3` within a second ([`t07-repro`](multi-child-vm-results/t07-repro.txt)). The screen showed the user list instead of her desktop ([`07b`](multi-child-vm-results/07b-greeter-after-aisyah-logout.png), [`07c`](multi-child-vm-results/07c-repro-zuhaira-then-greeter.png)). Her session stayed logged in and unlocked (`LockedHint=no`). Her time kept running, and clicking her name and typing her password took her back to her desktop. It happened both times I tried (16:27:29 and 16:41:27).

For the child in front, this looks like being thrown out because of a sibling, and she needs her password to get back. It isn't a time or permission problem. GDM seems to treat the end of the background display's session as a reason to show a login greeter, and that greeter takes the seat. Some things to try:

- End only the graphical session's scope rather than the whole user (`loginctl terminate-session <id>`), or kill the session's processes with `loginctl kill-session` and see whether GDM still starts a greeter;
- Remember the seat's active session before the logout and switch back to it afterwards (`loginctl activate <id>`) if it still exists;
- If neither helps, say in the docs that the child in front may have to log back in when another child's time ends.

### 2. One approved ask gives two notifications

After Zuhaira asked for 15 minutes through the menu and the hub gave them (test 6), her notification list had two items for the same event ([`10b`](multi-child-vm-results/10b-zuhaira-notifications-after-tests-7-10.png)):

- *"More time approved / You have 42 minutes left."* (clock icon, from `lfs-helper`, `crates/lfs-helper/src/text.rs`),
- *"More time / You have 42 minutes of computer time left."* (from `lfs-agent`, `crates/lfs-agent/src/enforce.rs`).

Only the agent's banner showed on screen; the helper's went straight to the list. That's harmless but untidy. The agent could skip its notification when the extra time answers the child's own ask, or the helper could skip its own.
