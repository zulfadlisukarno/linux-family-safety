# Release check in the VMs (v0.1.0)

The last check before tagging v0.1.0, on the same two VMs as the [step 3 check](step3-vm-check.md) (`lfs-hub` and `lfs-spike`). It installs from the `.deb` files that CI built, over the old script install (as an existing user would upgrade), and then from scratch after a purge (as a new user would). It also re-checks tests 21 and 23, which failed or were cut off in the step 3 check and were fixed in PR #10.

Results go in `docs/release-vm-results.md`, with screenshots in `docs/release-vm-results/`, on a branch `test/release-vm-results`. Mark each test pass or fail and note what was different from *Expected*. Black out the boot menu password and parent-code keys in screenshots.

## Setup

1. On the host, get the packages that CI built for the release pull request (or for `main` once it is merged): the artifact `packages-ubuntu-22.04` of the latest **CI** run, with `gh run download <run id> -R zulfadlisukarno/linux-family-safety -n packages-ubuntu-22.04 -D dist`. It holds `linux-family-safety_0.1.0_amd64.deb`, `lfs-hub_0.1.0_amd64.deb` and `lfs-hub-0.1.0-x86_64.tar.gz`. If `gh` can't download it, build them in the child VM instead: `git pull`, then `packaging/build-deb.sh` (files in `dist/`), and say so in the results.
2. Copy `lfs-hub_0.1.0_amd64.deb` to the hub VM and `linux-family-safety_0.1.0_amd64.deb` to the child VM.
3. Child VM: `sudo cp -a /etc/pam.d /root/pam.d.step3` (the PAM files with the step 3 install, to compare later), and note the current boot menu password (`sudo cat /etc/lfs/recovery-password`).
4. Keep a root shell open in the child VM (Ctrl+Alt+F3 as the admin user) in case the login breaks.

## Tests

| # | Do this | Expected |
|---|---|---|
| 1 | Hub VM: `sudo apt install ./lfs-hub_0.1.0_amd64.deb`. Save the output. | *Removed an earlier install from /usr/local* (or similar), the links and fingerprint. `systemctl is-active lfs-hub` says active; `/usr/local/bin/lfs-hub` is gone; `lfs-hub --version` says 0.1.0. |
| 2 | Sign in to the hub in the browser. | The same parent account, children and the paired child VM are all still there (data kept). 📸 **Computers** |
| 3 | Child VM: `sudo apt install ./linux-family-safety_0.1.0_amd64.deb`. Save the output. | *Removed an earlier test install … from /usr/local*, then `su`, SSH and *Boot menu: password set*. No errors. `lfs-agent` and `lfs-setup` are in `/usr/sbin`, nothing left in `/usr/local/sbin`. |
| 4 | `sudo lfs-setup status` and `grep -c pam_lfs /etc/pam.d/gdm-password /etc/pam.d/login /etc/pam.d/su`. | Status shows kid managed and the computer paired. Exactly 1 line in each file. `sudo cat /etc/lfs/recovery-password` is the same as in setup step 3. |
| 5 | Log in as kid at the GNOME login screen, approve 15 min on the hub. | Waiting message, then the desktop with the time icon. |
| 6 | **Test 21 again.** Log kid out and revoke its time (`sudo loginctl terminate-user kid; sudo lfs-agent revoke kid`). Log in as kid, press **Not now** on the hub, press Enter to ask again and **Not now** again, 3 times. | After the last: *"No more asks for now. Ask again later."* with *"Press Escape to go back"* in the field, **not cut off**, and it stays (no *Sorry, password authentication didn't work*). Escape goes back to the user list. 📸 |
| 7 | **Test 23 again.** Log kid in with 30 min. On the hub press **+15 min**, then after the notification, **End now**. | A *More time* notification within about 10 s, even with plenty of time left 📸. After End now, the *ended* notification shows for about 10 s, then the screen locks 📸. |
| 8 | Ask for 15 min from the time icon's menu and watch the menu while the hub approves. | The menu redraws with the new time without reopening it. |
| 9 | `sudo apt remove linux-family-safety`. Then `sudo diff -r /root/pam.d.step3 /etc/pam.d`, `ls /etc/ssh/sshd_config.d/ /etc/grub.d/`, `grep -c lfs /boot/grub/grub.cfg`. | The diff shows only the `pam_lfs` lines gone (no other change). No `10-lfs.conf`, no `01_lfs_password` or `09_lfs_linux`, `10_linux` executable again, 0 in grub.cfg. kid logs in at the login screen **without** waiting for a parent. `/etc/lfs/recovery-password` is still there. |
| 10 | Reinstall: `sudo apt install ./linux-family-safety_0.1.0_amd64.deb`. | No *next steps* message (kid is still managed and it is still paired). Boot menu password set, the **same** as before. Login waits for a parent again. Hub **Computers > Boot password** still matches. |
| 11 | **From scratch:** `sudo apt purge linux-family-safety`. In the hub, **Remove** the child VM under **Computers**. | `getent group lfs-children` prints nothing; `/etc/lfs` and `/var/lib/lfs-agent` are gone; kid's account is still there. |
| 12 | `sudo apt install ./linux-family-safety_0.1.0_amd64.deb`. Save the output. | It prints a **new** boot menu password and *Next: … sudo lfs-setup add-child USER … sudo lfs-agent pair*. |
| 13 | `sudo lfs-setup add-child kid`, then pair with a new code from the hub (`sudo lfs-agent pair`). | kid is managed (adding a group member asks for no password); pairing works. Within a minute, **Computers > Boot password** shows the new password from test 12. 📸 (blacked out) |
| 14 | Log in as kid and approve 15 min on the phone notification (or the hub page). | Waiting, then the desktop. |
| 15 | Reboot. At the GRUB menu press `e`. Type `parent` and the new password. Then press Escape and let it start normally. | `e` asks for user and password; the new password works. Starting normally needs no password. |
| 16 | Hub VM: `sudo apt remove lfs-hub`, then install the `.deb` again. | The service stops on remove and comes back on install with all data (the parent account still works). |

## Results template

```markdown
# Release check results (v0.1.0)

Run on <date> against <commit or CI run>. Packages: <from CI run N / built in the VM>.

| # | Test | Result |
|---|---|---|
| 1 | Hub upgrade from script install | |
...

## Findings
```
