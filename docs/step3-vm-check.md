# Step 3 check in the VMs

Checks step 3 on the same two VMs as the [two-VM test](two-vm-test.md) (`lfs-hub` and `lfs-spike`). It covers parent codes when the hub is down, the hardening, and three screen changes from step 2 that weren't seen yet. Phone notifications need a real phone and aren't part of this.

Results go in `docs/step3-vm-results.md`, with screenshots in `docs/step3-vm-results/`, the same way as before. Mark each test pass or fail, and note what was different from *Expected*.

## Setup

1. Hub VM: build `lfs-hub` from `main` (in the child VM, as before), copy it over, and run `sudo ./install.sh` again. Data is kept.
2. Child VM: `git pull` on `main`, `cargo build --release`, then `sudo ./spike/install.sh --child kid`. Save the **boot menu password** it prints. Check the output says `su`, SSH and *Boot menu: password set*.
3. If the child VM isn't paired with the hub any more, pair it again (`sudo lfs-agent pair`).
4. On the host, install `oathtool` (CachyOS: `sudo pacman -S oath-toolkit`). It stands in for the authenticator app: `oathtool --totp -b <key>` prints the current code.
5. Open the hub's **Computers** page and press **Parent code** for the child VM. Keep the key under the QR code (without spaces) for `oathtool`. 📸 of that page.

## Tests

Between the code tests (5–7 and 9), log kid out with `sudo loginctl terminate-user kid` and clear its time with `sudo lfs-agent revoke kid`, or the next login goes straight in with the time it has.

| # | Do this | Expected |
|---|---|---|
| 1 | Hub up. Log in as kid at the GNOME login screen, and approve 15 min on the hub. | As before: approved, logged in. Log out after. |
| 2 | Stop the hub (`sudo systemctl stop lfs-hub` in the hub VM). Wait 15 s. Log in as kid. | *"Can't reach the Family Safety hub. A parent can give you a code from their authenticator app."* and a field labelled *Parent code (or press Enter to wait)*. 📸 |
| 3 | Type `000000` and press Enter. | *"That code didn't work. Check it and try again."* and the field again. 📸 |
| 4 | Type the code from `oathtool --totp -b <key>`. | Logged in. The time icon shows about `1h00`. |
| 5 | Log out. Log in again and type the **same** code (within 30 s), then a fresh one. | The same code doesn't work; a fresh code does. |
| 6 | Log out. Log in, and press Enter with an empty field. | *"Waiting for a parent to approve on this computer…"*. `sudo lfs-agent approve kid 15` from an admin console lets kid in. |
| 7 | Log out. Log in and type 5 wrong codes. | After the 5th: *"Too many wrong codes. Try again in 5 minutes."*. Logging in again right away doesn't ask for a code; it says to try in a few minutes or wait for a parent. 📸 |
| 8 | Start the hub again. Within about 20 s look at its Home page. | Kid's time from tests 4–6 is under **Time left**, and **End now** works. |
| 9 | On **Children**, set kid to *Give time once a day, then ask for a code* with 20 minutes. Wait 40 s, stop the hub, then log in as kid twice (log out in between). | First login gets in with no code (`20m`); the second asks for a code. |
| 10 | Set kid to *Don't let them log in*. Wait 40 s, stop the hub, then log in as kid. | Refused: *"Can't reach the Family Safety hub. Try again later."* with *Press Enter to ask again*. Then set kid back to *Ask for a parent code* and start the hub. |
| 11 | Text console: Ctrl+Alt+F3, log in as kid. | Waits for a parent, as at the login screen. Approve on the hub, check you get in, and log out. |
| 12 | From an admin terminal: `su - kid` (with kid's password). | Waits for a parent too. Pressing Ctrl+C gives up cleanly. |
| 13 | From the host: `ssh kid@<child-ip>`. Then `ssh <admin>@<child-ip>`. | Kid is refused; the admin gets in. |
| 14 | Reboot the child VM and hold Esc (or Shift) to get the GRUB menu. 📸 | No *recovery mode* entries. *Advanced options* asks for a user name and password. |
| 15 | Press `e` on the first entry. | Asks for user name and password. `parent` and the printed password open the editor. Press Esc without changing anything. |
| 16 | Let the first entry start normally. | Starts with no password. |
| 17 | Hub **Computers** page. | The child VM has a **Boot password** button, and its page shows the same password the installer printed. |
| 18 | Kid logged in with time. From the host, cut the VM's network: `virsh domiflist lfs-spike`, then `virsh domif-setlink lfs-spike <vnetN> down`. Wait 2 minutes. | Hub Home shows **Not reporting**: *"… stopped reporting … while Kid was using it."* 📸 Kid's session keeps counting down on the VM. Set the link up again; the card goes away within about 20 s. |
| 19 | Kid logged in. Shut down the child VM normally. Wait 2 minutes. | No **Not reporting** card. |
| 20 | Child VM: `sudo timedatectl set-ntp false; sudo date -s '+10 minutes'`. Wait 30 s. | Hub **Computers** says *"Its clock is 10 min fast."* Then `sudo timedatectl set-ntp true` and the warning goes away. |
| 21 | Kid with no time left: log in at the GNOME login screen and press **Not now** on the hub; press Enter to ask again and **Not now** again, 3 times. | After the last: *"No more asks for now. Ask again later."* with *"Press Escape to go back"* in the field, not cut off, stays on screen (no *Sorry, password authentication didn't work*). 📸 |
| 22 | Kid logged in: open the time icon's menu, ask for 15 min, and watch the menu while the hub approves. | The menu redraws with the new time and answer, without reopening it. |
| 23 | With kid logged in, press **+15 min** on the hub, then **End now**. | Kid gets a *More time* notification within about 10 s (also with plenty of time left). After End now, the *ended* notification shows for about 10 s, then the screen locks. 📸 |

## Send back

Commit `docs/step3-vm-results.md` and the screenshots to a new branch `test/step3-vm-results`, and push it. Include `journalctl -u lfs-agent -b` from the child VM if anything failed.

## Clean up

Nothing special. To take the boot password off, run `sudo ./spike/uninstall.sh`, which also removes everything else.
