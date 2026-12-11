# Two-VM test: hub and child computer on real Ubuntu

Step 2, part 4. This checks the whole of step 2 together on a real GNOME desktop: the hub on its own machine, a child's computer paired with it, approvals from the hub's web app, the time icon with *Ask for more time*, *Press Enter to ask again* at the login screen, and approved time surviving a reboot.

Results go in `docs/two-vm-results.md`, with screenshots and logs in `docs/two-vm-results/`, the same way as [spike-results.md](spike-results.md).

## Setup

Same host and tools as the spike: libvirt/KVM on the host, `virsh screenshot` to see a screen, `virsh send-key` to type, SSH for commands and logs. Both VMs go on libvirt's `default` NAT network, so they can see each other (mDNS included) and the host can reach both.

### Hub VM `lfs-hub`

1. Ubuntu 26.04 server cloud image (`resolute-server-cloudimg-amd64.img`), imported like the spike VM with `virt-install --import --cloud-init`. 1 GB RAM, 1 vCPU and a 10 GB disk are plenty. No desktop.
2. Build the hub in the child VM, which already has Rust (step "Child VM" below; Ubuntu's Rust 1.93 is enough since the fixes after the first run), and copy it over:
   ```bash
   # in lfs-spike, in the repo
   cargo build --release -p lfs-hub
   scp target/release/lfs-hub packaging/hub/install.sh packaging/hub/lfs-hub.service <admin>@<hub-ip>:
   ```
   (Or download `lfs-hub-x86_64` from the latest CI run on `main`.)
3. In the hub VM: `chmod +x install.sh lfs-hub && sudo ./install.sh`. Save the printed **setup code** and **fingerprint**.
4. Create the parent account and the child. From the host, with a browser or with `curl`. Every form POST needs `-H "Origin: https://<hub-ip>:8443"`, and `--cacert ca.pem` once you've fetched `http://<hub-ip>:8080/ca.pem` (`/ca.crt` is the same certificate in DER, for phones):
   - `GET /setup`, then `POST /setup` with `code`, `display_name=Zul`, `username=zul`, `passphrase`, `passphrase2`. Keep the session cookie (`-c/-b cookies.txt`).
   - `POST /children` with `display_name=Kid&username=kid`.

   "Pressing" a hub button below means sending the same form POST the button sends. Read the form actions from `GET /live`, for example `/requests/{id}/approve` with `minutes=30`, `/requests/{id}/deny`, `/children/{id}/extend`, `/children/{id}/end`. A screenshot of the dashboard in a real browser at least once (approval card and *asks for … more* card) is welcome.

### Child VM `lfs-spike`

1. Start from the existing VM. Remove the spike first: `sudo ./spike/uninstall.sh` in the old checkout.
2. `git pull` on `main` (or a fresh clone), then `cargo build --release` and `sudo ./spike/install.sh --child kid`.
3. Check the installer put `ask_again=3` on the `gdm-password` line, and that `/etc/xdg/autostart/lfs-helper.desktop` and `/usr/local/bin/lfs-helper` exist.
4. Check Ubuntu's AppIndicator extension is enabled for kid (`gnome-extensions list --enabled` as kid should include `ubuntu-appindicators@ubuntu.com`). `ubuntu-desktop-minimal` should have it. If it doesn't, install `gnome-shell-extension-appindicator` and write that down: it means the icon needs a dependency.

## Tests

Write down what happens for each test, with timings where they matter and a `virsh screenshot` at the moments marked 📸.

| # | Do this | Expected |
|---|---|---|
| 1 | In the child VM run `sudo lfs-agent pair` with no `--hub`. In the hub's **Computers** page, type `Study PC` and get a pairing code. First type a wrong code, then pair again with the right one. | The agent finds the hub on its own (mDNS) and shows the same fingerprint the hub installer printed. The wrong code gets *"wrong code (or that is not your hub)"*. The right one says *Paired as "Study PC"*, and the hub lists the computer. The agent log says `connected to hub`. |
| 2 | Log out, sign in as **kid**. On the hub, press **30 min**. 📸 waiting, 📸 desktop | *"Waiting for a parent to approve…"*. The hub shows *"Kid wants to use Study PC"*. After approval, *"Approved: you have 30 minutes."*, then the desktop. Time from button to `kid allowed` in the log. |
| 3 | Look at the top bar as kid. Open the icon's menu: click it if you can drive the mouse (`virsh qemu-monitor-command lfs-spike --hmp 'mouse_move …'` / `'mouse_button 1'`), or read the menu over D-Bus as kid (see the note below). 📸 top bar, 📸 open menu | An icon with a label like `29m`. The menu shows *"29 minutes left"* and *Ask for more time* with 15 minutes / 30 minutes / 1 hour. The label counts down. |
| 4 | Ask for **15 minutes** from the menu. On the hub, press **Give 15 min**. 📸 hub card, 📸 notification | The hub shows *"Kid asks for 15 min more on Study PC"* with **Give 15 min** first. The child gets *"More time approved"*, *"You have … left"*, and the label jumps up by 15. |
| 5 | Ask for **30 minutes**, press **Not now** on the hub, then ask again straight away. | Notification *"A parent said not now"*. The second ask gives *"A parent said not now. You can ask again in a minute."* A minute later asking works again (press Not now to clear it). |
| 6 | On the hub press **+15 min**, then **End now**. | The label follows within about 10 s. After End now the screen locks, and kid is logged out about 60 s later. |
| 7 | At the login screen sign in as kid, press **Not now** on the hub. Wait 10 s. Then press Enter, and approve 15 min. 📸 right after Not now, 📸 at 5 s, 📸 at 10 s | **The key test for finding 7.** *"A parent said not now."* stays and *"Press Enter to ask again"* appears. Does GDM's *"Sorry, password authentication didn't work"* still appear at any point? Enter sends a new request (visible on the hub), and approval opens the desktop. |
| 8 | Log out, sign in as kid, answer nothing for 5 minutes. 📸 at 4:35, 📸 at 5:05 | At about 4:30, *"No answer from a parent yet. Try again later."* with *"Press Enter to ask again"*. Write down what the greeter does at 5:00 (idle reset?) and what is on screen when you wake it. |
| 9 | Sign in as kid, press Not now, then at the *Press Enter* prompt press **Cancel** (or Escape). 📸 | Back at the password prompt. Write down which message GDM shows, if any. |
| 10 | Lock the screen (Super+L) while time is running, then let time run out (approve **Custom: 2** first). At the lock screen try to unlock, press Not now on the hub. 📸 | The lock screen also shows *"Press Enter to ask again"*: lock and unlock use `gdm-password` too. |
| 11 | **Reboot keeps time.** Sign in as kid with **30 min**. Note the time left. As admin over SSH: `sudo reboot`. Wait 2 minutes after it comes back, then sign in as kid. | No request: kid gets straight in. Time left ≈ (30 min − time since approval), not 30 again and not 0. `journalctl -u lfs-agent` shows `restored time for 1 of 1 saved grant(s)`. `/var/lib/lfs-agent/grants.json` is mode 600. |
| 12 | **Logged in without time.** As kid with **Custom: 2** minutes, as admin run `sudo systemctl stop lfs-agent` straight away. Wait 3 minutes, then `sudo systemctl start lfs-agent`. 📸 | About 20 to 35 s after the start, the log says `kid is logged in without time` and the screen locks, and kid is logged out about 60 s later. |
| 13 | **Hub down.** In the hub VM: `sudo systemctl stop lfs-hub`. Sign in as kid. Then approve locally: `sudo lfs-agent approve kid 15`. Ask for 15 minutes from the icon, and check `sudo lfs-agent status`. Approve locally again. Start the hub again. | *"Can't reach the Family Safety hub. A parent can approve on this computer."* Local approval opens the desktop. The ask appears as `asks +15 min` in `status`, and the local approve answers it (*"More time approved"*). |
| 14 | Text console: Ctrl+Alt+F3, log in as kid, press Not now on the hub. | Only *"A parent said not now."*, then `Permission denied`: no *Press Enter* prompt on the console, on purpose. |
| 15 | Admin signs in at any point. | Never held. The top-bar icon does not appear for admin (the helper quits for accounts it doesn't manage). |

**Menu over D-Bus**, if you can't click (run as kid over SSH):

```bash
sudo -u kid DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$(id -u kid)/bus bash -c '
N=$(busctl --user list --no-legend | awk "/StatusNotifierItem/ {print \$1}" | head -1)
gdbus call --session -d "$N" -o /StatusNotifierItem -m org.freedesktop.DBus.Properties.Get org.kde.StatusNotifierItem XAyatanaLabel
gdbus call --session -d "$N" -o /MenuBar -m com.canonical.dbusmenu.GetLayout -- 0 -1 "[\"label\",\"enabled\"]"
# click an item: gdbus call --session -d "$N" -o /MenuBar -m com.canonical.dbusmenu.Event ID clicked "<\"\">" 0
'
```

`lfs-helper status` and `lfs-helper ask 15` as kid do the same as the menu from a terminal.

## Send back

- `docs/two-vm-results.md`: a summary table like the spike's (✅ / ⚠️ / ❌ per test) and a finding for anything unexpected, with the exact text seen on screen.
- Screenshots in `docs/two-vm-results/`.
- Logs from the child VM: `journalctl -b -u lfs-agent > lfs-agent.log` and `journalctl -b | grep -i -E "pam_lfs|gdm" > gdm.log`; from the hub VM: `journalctl -u lfs-hub > lfs-hub.log`. Remove the setup code and passphrases if they appear.
- Commit on a branch `test/two-vm-results` and push, or send the files back in the thread.

## Clean up

Keep both VMs: step 3 reuses them. To remove everything later: `sudo ./spike/uninstall.sh --purge` in the child VM, `sudo ./install.sh --uninstall` in the hub VM.
