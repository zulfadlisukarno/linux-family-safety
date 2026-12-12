# Spike: holding the Ubuntu login until a parent approves

This spike checks that design Option A (a PAM module in the account stack) works with the real GNOME login screen on **Ubuntu 26.04 LTS**, before we build the hub.

What's in the spike:

- `pam_lfs.so` (`crates/pam-lfs`): the real PAM module, as designed.
- `lfs-agent` (`crates/lfs-agent`): a stand-in agent. It keeps time and locks and logs out through logind like the real one will. The parent's phone talks to a **temporary approval page** on port 8080 instead of the hub. That page is protected only by a random key in its link, so use it on a test machine only.
- `spike/install.sh` and `spike/uninstall.sh`.

Admin accounts are never held: only members of the `lfs-children` group are. If something goes wrong you can always sign in as your admin account and run the uninstall script.

## 1. Set up a test VM

1. Download the Ubuntu 26.04 LTS desktop ISO from ubuntu.com.
2. Create a VM in GNOME Boxes or VirtualBox (4 GB RAM, 25 GB disk). Use **bridged** networking in VirtualBox so your phone can reach the VM. GNOME Boxes' default works from the host PC.
3. Install Ubuntu and create your normal (admin) account.

## 2. Get the spike onto the VM

**Option A: download the build from GitHub (no Rust needed).** Open the repo's *Actions* tab, open the latest successful *CI* run for the spike branch and download the `lfs-spike-x86_64` artifact. In the VM:

```bash
cd ~/Downloads && unzip lfs-spike-x86_64.zip -d lfs-spike && cd lfs-spike
chmod +x install.sh uninstall.sh lfs-agent
```

**Option B: build it yourself** (a good first Rust exercise):

```bash
sudo apt install -y git build-essential libpam0g-dev curl
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # then open a new terminal
git clone https://github.com/zulfadlisukarno/linux-family-safety && cd linux-family-safety
git checkout spike/login-gate     # until the pull request is merged
cargo build --release
cd spike
```

## 3. Install

```bash
sudo ./install.sh --child kid
```

This creates the user `kid` if needed (it asks for a password) and prints a link like `http://192.168.1.50:8080/?key=…`. Open that link on your phone or host PC and keep it open.

## 4. Tests

Write down what happens for each test; photos of the screen are perfect.

| # | Do this | Expected |
|---|---|---|
| 1 | Log out. Sign in as **your admin account**. | Normal login, no waiting. |
| 2 | Log out. Sign in as **kid**. | After the password, the login screen shows *"Waiting for a parent to approve…"*. The parent page shows the request. |
| 3 | Sign in as kid and don't answer for 5 minutes. | The message updates to *"Still waiting… (0:30)"*, *"(1:00)"* and so on. At 4:30 it says *"No answer from a parent yet. Try again later."* and goes back to the password prompt (just before the login screen's own 5-minute idle limit). |
| 4 | Sign in as kid again. On the parent page, press **15 min**. | *"Approved: you have 15 minutes."* shows for a few seconds, then the desktop opens (5 to 10 seconds in all). |
| 5 | Press Super+L to lock, then unlock as kid. | Unlocks normally, no new request (time is still running). |
| 6 | Log out. As admin run `sudo lfs-agent revoke kid` (or press **End now** on the parent page) so the 15 minutes from test 4 stop. Sign in as kid again and press **Not now**. | Login screen says *"A parent said not now."* and goes back to the password prompt. |
| 7 | Sign in as kid, then press **Cancel** on the login screen while it waits. | The request disappears from the parent page within a few seconds. |
| 8 | Sign in as kid and approve **Custom: 6** minutes. Keep using the desktop (move the mouse now and then) so GNOME's own 5-minute idle lock doesn't kick in. | After about 1 minute a notification says *"5 minutes of computer time left"*. After 5 minutes it is replaced by *"1 minute"*. At 6 minutes the screen locks. |
| 9 | After test 8 locks, try to unlock as kid. | The lock screen waits for approval and the request shows on the parent page. If you do nothing, kid is logged out about 1 minute after the lock. |
| 10 | Repeat 8, but when it locks press **+15 min** (or approve the new request). | It unlocks and kid is not logged out. |
| 11 | Run `sudo lfs-agent revoke kid` first. At the login screen press Ctrl+Alt+F3 and log in as kid on the text console. Approve within 50 seconds. Then try again and don't answer. | Shows the waiting message and opens after approval. Unanswered, it says *"No answer from a parent yet"* at 0:55, before `login` gives up at 60 s. Ctrl+Alt+F1 (or F2) goes back. |
| 12 | As admin: `sudo systemctl stop lfs-agent`. Then try to sign in as kid. | Refused with *"Family Safety is not running on this computer."* Admin still signs in fine. Start it again with `sudo systemctl start lfs-agent`. |
| 13 | Reboot, then sign in as kid. | Same as test 2: the agent is running before the login screen appears. |

You can also approve from a terminal on the VM: `sudo lfs-agent status`, `sudo lfs-agent approve kid 30`, `sudo lfs-agent deny kid`, `sudo lfs-agent revoke kid` (ends running time now; on a paired computer the hub's time comes back at the next sync, so use **End now** in the hub there).

## 5. Send back

- Your notes for each test, especially 3 (how long GDM waits) and 8 to 10 (lock and logout).
- The logs, from an admin terminal:

```bash
journalctl -b -u lfs-agent > lfs-agent.log
journalctl -b | grep -i -E "pam_lfs|gdm" > gdm.log
```

## 6. Remove

```bash
sudo ./uninstall.sh          # add --purge to also remove the group and settings
```

## Known gaps (on purpose, for the spike)

- The approval page has no proper login and no HTTPS. The hub replaces it in step 2.
- Warnings use `notify-send` and enforcement uses `loginctl`; step 2 moves to D-Bus.
- The timer is in memory: restarting the agent forgets granted time.
- Time spent suspended is not counted.
