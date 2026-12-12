# Release check results (v0.1.0)

Run on 2026-12-12 (VM clocks, UTC) on the same two VMs as the [step 3 check](step3-vm-results.md), following [release-vm-check.md](release-vm-check.md) on `release/v0.1` at `04415ba` (*Release packaging and docs for v0.1.0 (step 4)*). Packages: from **CI run [48944083945](https://github.com/zulfadlisukarno/linux-family-safety/actions/runs/48944083945)** (the `pull_request` run of PR #11, success), artifact `packages-ubuntu-22.04`, fetched with `gh run download`. Nothing was built in the VMs.

| File | SHA-256 |
|---|---|
| `linux-family-safety_0.1.0_amd64.deb` | `9dfd269daf44c19c5e7af9067524fad3f49a15dc7476ac82c0c182fc03a25fbb` |
| `lfs-hub_0.1.0_amd64.deb` | `56fad214215bcbd874a21d4ae5a8334d4411e215f20a165a29624fd54e5144d1` |
| `lfs-hub-0.1.0-amd64.tar.gz` | `d879142a11f91e6c7915bb3ba2e2c2ebb5379735df04579d1bb628d39fdad62d` |

Screenshots and command output are in [`release-vm-results/`](release-vm-results/). Both boot menu passwords, the pairing code and the parent passphrase are removed from all of them.

## Summary

**All 16 tests pass. The packages are ready for v0.1.0, with two small findings.** Upgrading from the script install keeps all hub data, the pairing and the boot password. Remove takes out exactly what the install added. Purge and a fresh install behave as a new user would expect. The two tests carried over from the step 3 check pass now: the *"No more asks"* screen fits and stays up (test 6), and *More time* and *ended* notifications both show, with 10 s before the lock (test 7).

**Findings:**
- `sudo lfs-agent revoke kid` is undone within seconds while the hub has time for kid. The guide's step for test 6 depends on it, so I used **End now** on the hub instead ([finding 1](#1-lfs-agent-revoke-doesnt-stick-while-the-hub-has-time-for-the-child)).
- If the child isn't touching the computer, an earlier *More time* banner stays up and hides the *ended* one ([finding 2](#2-an-idle-more-time-banner-hides-the-ended-one)).
- Guide nit: the tarball is named `lfs-hub-0.1.0-amd64.tar.gz`, not `…-x86_64.tar.gz`.

| # | Test | Result |
|---|---|---|
| 1 | Hub upgrade from script install | ✅ Pass. *"Replaced an earlier install of the hub from /usr/local (data kept)."*, the two links, fingerprint `82F7 3A2E 7492`. `active`; `/usr/local/bin/lfs-hub` and `/etc/systemd/system/lfs-hub.service` gone; `/usr/bin/lfs-hub`; `lfs-hub 0.1.0` ([output](release-vm-results/t01-hub-install.txt)) |
| 2 | Sign in, data kept | ✅ Pass. Fresh sign-in with the parent's passphrase worked. Kid and the paired *Study PC · online* are there 📸 [`02`](release-vm-results/02-hub-computers-after-upgrade.png) |
| 3 | Child upgrade from script install | ✅ Pass. *"Removed an earlier test install of Linux Family Safety from /usr/local."*, `su: done`, *SSH: children are refused*, *Boot menu: password set*. No errors. `lfs-agent` and `lfs-setup` in `/usr/sbin`; `/usr/local/sbin` and `/usr/local/bin` empty ([output](release-vm-results/t03-child-install.txt)) |
| 4 | `lfs-setup status`, PAM lines, boot password | ✅ Pass. *Children: kid … Boot menu: password set, Hub: paired, Agent: running*. 1 `pam_lfs` line each in `gdm-password`, `login` and `su`. Boot password byte-identical to setup step 3. Compared with `/root/pam.d.step3`, only the comment marker changed (`# added by linux-family-safety spike` → `# added by linux-family-safety`) ([output](release-vm-results/t04-status.txt)) |
| 5 | Kid logs in, hub approves 15 min | ✅ Pass. *"Waiting for a parent to approve…"*, then the desktop with `15m` in the top bar (helper from `/usr/bin`) |
| 6 | **Test 21 again** | ✅ **Pass.** After the 4th Not now: *"No more asks for now. Ask again later."* with *"Press Escape to go back"* in the field, **not cut off** 📸 [`06a`](release-vm-results/06a-no-more-asks.png). 10 frames 3–30 s later are pixel-identical in the message area; **no GDM "Sorry"** ([`06b`](release-vm-results/06b-after-30s.png)). Escape goes back to the user list. ⚠️ The guide's `lfs-agent revoke` didn't clear kid's time ([finding 1](#1-lfs-agent-revoke-doesnt-stick-while-the-hub-has-time-for-the-child)); I used the hub's **End now** instead |
| 7 | **Test 23 again** | ✅ **Pass**, with the child active (pointer moving). *More time: "You have 45 minutes of computer time left."* 3.9 s after **+15 min** with 30 min left 📸 [`07a`](release-vm-results/07a-more-time-notification.png). After **End now**: *"A parent ended your computer time / The screen locks in a few seconds. Save your work…"* at 3.9 s, on screen until the lock at 14.0 s (agent: notify 08:37:31.57, lock 08:37:41.62) 📸 [`07b`](release-vm-results/07b-ended-notification.png), [`07c`](release-vm-results/07c-locked-10s-later.png). ⚠️ On the first try, with no input, the *More time* banner stayed up and the *ended* one never showed ([finding 2](#2-an-idle-more-time-banner-hides-the-ended-one)) |
| 8 | Menu redraws while the hub approves | ✅ Pass. Open menu: *"Asked for 15 minutes more. Waiting for a parent…"* → *"30 minutes left / A parent gave you more time."* within 2 s, without reopening ([`08a`](release-vm-results/08a-menu-waiting.png), [`08b`](release-vm-results/08b-menu-redrawn.png)) |
| 9 | `apt remove` | ✅ Pass. `diff -r` shows only the two added lines per file gone (`pam_unix` requisite + `pam_lfs`), nothing else. No `10-lfs.conf`; no `01_lfs_password` or `09_lfs_linux`; `10_linux` is `-rwxr-xr-x`; `grep -c lfs grub.cfg` = 0 (recovery entries back). Kid (no time) logged straight in, no request, no time icon ([`09`](release-vm-results/09-kid-in-without-gate.png)). `/etc/lfs/recovery-password` kept ([output](release-vm-results/t09-remove.txt)) |
| 10 | Reinstall | ✅ Pass. No *Next* message. Boot password set and byte-identical to before; the hub's **Boot password** page still matches. Kid's login waited for a parent again (hub request in 0.5 s) ([output](release-vm-results/t10-reinstall.txt)) |
| 11 | Purge, remove on hub | ✅ Pass. `getent group lfs-children` empty; `/etc/lfs`, `/var/lib/lfs-agent` and `/etc/default/linux-family-safety` gone; kid's account still there; no `pam_lfs` left. Hub: *No computers yet.* ([output](release-vm-results/t11-purge.txt)) |
| 12 | Fresh install | ✅ Pass. A **new** boot password (differs from the old one), then *"Linux Family Safety is installed. Next: 1. … sudo lfs-setup add-child USER  2. … sudo lfs-agent pair"* ([output](release-vm-results/t12-fresh.txt)) |
| 13 | `add-child`, pair | ✅ Pass. `add-child kid` asked for no password. Pairing found the hub once (fingerprint matched) and paired as *Study PC*. The new boot password was on the hub 10 s after the agent connected (`gave the hub this computer's boot password`); the old one isn't there 📸 [`13`](release-vm-results/13-boot-password-new.png) (blacked out) |
| 14 | Kid logs in, approve | ✅ Pass. Approved on the hub page (no phone in this setup); desktop with `15m` |
| 15 | GRUB `e` with the new password, then start | ✅ Pass. Menu has no recovery entries ([`15a`](release-vm-results/15a-grub-menu.png)). `e` asks for user and password; the **old** password gives *"error: access denied"* ([`15b`](release-vm-results/15b-old-password-denied.png)); `parent` + the new one opens the editor ([`15c`](release-vm-results/15c-editor-new-password.png)). Esc, then Enter: started with no prompt. Needed the test-only menu setting from the step 3 check (see *Setup*) |
| 16 | Hub remove and reinstall | ✅ Pass. On remove: `inactive`, ports 8443/8080 closed, *"The hub's data … is kept in /var/lib/private/lfs-hub"*. On install: `active`, a fresh sign-in works, Kid, *Study PC · online* and kid's running time (12 min) all still there ([remove](release-vm-results/t16-hub-remove.txt), [install](release-vm-results/t16-hub-reinstall.txt)) |

## Setup

- **Host and method:** as in the earlier VM checks: libvirt/KVM, `virsh screenshot` and `send-key`, QMP pointer events for clicks and pointer moves, SSH as the admin user `parent`, the hub driven with `curl` and screenshotted with headless Chrome. No sudo on the host.
- **Starting point:** both VMs as the step 3 check left them (script installs from `37ae8da`, paired as *Study PC*). PAM files backed up to `/root/pam.d.step3`; boot password checked against the one saved then. An admin console was kept open on tty3 throughout; it wasn't needed.
- **Package metadata** checked with `dpkg-deb -I`/`-c` in the VMs: the child package installs to `/usr/sbin`, `/usr/bin`, `/usr/lib/x86_64-linux-gnu/security/pam_lfs.so` and `/usr/lib/systemd/system`; the hub package to `/usr/bin/lfs-hub` and `/usr/lib/systemd/system/lfs-hub.service`.
- **Boot menu (test 15):** the cloud image hides the menu with `GRUB_TIMEOUT=0`. As in the step 3 check, `/etc/default/grub.d/99-test-menu.cfg` (`GRUB_TIMEOUT_STYLE=menu`, `GRUB_TIMEOUT=30`) showed it for the test. I removed it and re-ran `update-grub` afterwards; `grub.cfg` is back to `timeout_style=hidden`, `timeout=0`.
- **Test 7 pointer moves:** the pointer was moved 20 px every 0.7 s during the second try, like a child using the computer (see finding 2).
- `apt` printed needrestart's *"User sessions running outdated binaries: parent @ session #66: login"*. That's the tty3 admin login, which had loaded the old PAM module; it doesn't matter.

## Findings

### 1. `lfs-agent revoke` doesn't stick while the hub has time for the child

The guide's test 6 starts with `sudo loginctl terminate-user kid; sudo lfs-agent revoke kid`. The agent logged `revoked kid` at 08:31:43. Kid logged in again 9 s later and went **straight to the desktop** with no request, and `lfs-agent status` showed `kid 13m31s`. The hub still had kid's 15 minutes from test 5, and the agent's next sync with the hub brought them back. No request reached the hub.

So a parent who revokes on the computer while the hub is up only stops the child for up to 10 seconds. That's probably the intended split (the hub's time wins), but nothing says so: [spike-login-gate.md](spike-login-gate.md) describes `revoke` as *"ends running time now"*. The [step 3 guide](step3-vm-check.md) uses it with the hub stopped, where it does stick. Either revoke should tell the hub (like local approvals do), or the docs and the release check should say to use **End now** on the hub. In this run, **End now** worked every time.

### 2. An idle *More time* banner hides the *ended* one

On the first try at test 7 the VM got no input. The *More time* banner from **+15 min** stayed on screen for over 30 s, apparently because GNOME doesn't time out banners while the user is idle (with pointer moves it went away after about 4 s). **End now** came 15 s after +15. The agent sent the *ended* notification (no error in the log) and locked 10 s later, but the screen showed the *More time* banner the whole time and the *ended* one never appeared ([`07d`](release-vm-results/07d-idle-first-try-banner-blocked.png)). With pointer activity, the *More time* banner went away after about 4 s and the *ended* one showed for the full 10 s (test 7 above).

This is a corner case (a child who isn't touching the computer can't read it anyway). It could be closed by having *ended* replace the last notification: `notify()` only keeps the id of critical notifications, so *More time*, which isn't critical, can't be replaced. Keeping its id too would let *ended* take its place.

## Clean up

Both VMs are kept, now with the 0.1.0 packages installed: `lfs-hub` on `lfs-hub`, and `linux-family-safety` on `lfs-spike` (fresh install from test 12, kid managed, paired as *Study PC*, new boot password). The test-only GRUB file is removed. `apt purge linux-family-safety` in the child VM removes everything.
