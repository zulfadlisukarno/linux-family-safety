# Several children on one computer: VM check

Checks that Linux Family Safety handles **three children on one computer**, each approved and timed on their own, including two children logged in at once with GNOME's *Switch User*. Earlier VM checks used one child (`kid`). Uses the same VMs as the [release check](release-vm-check.md): `lfs-hub` and `lfs-spike` with the 0.1.0 packages installed and paired as *Study PC*.

Results go in `docs/multi-child-vm-results.md`, with screenshots in `docs/multi-child-vm-results/`, on a branch `test/multi-child-vm-results`. Mark each test pass or fail and note what was different from *Expected*. Black out passwords and parent-code keys.

## Setup

1. Child VM: make two more **standard** accounts with passwords, and make all three managed:
   ```bash
   sudo adduser --disabled-password --gecos Aisyah aisyah && echo 'aisyah:<password>' | sudo chpasswd
   sudo adduser --disabled-password --gecos Zuhaira zuhaira && echo 'zuhaira:<password>' | sudo chpasswd
   sudo lfs-setup add-child aisyah
   sudo lfs-setup add-child zuhaira
   ```
   `kid` stays as the third child (it plays *Naura* in this guide).
2. Hub: under **Children**, add `aisyah` and `zuhaira` (with display names Aisyah and Zuhaira). `kid` is already there. Leave every child's *when the hub can't be reached* rule on **Ask for a parent code**, except Zuhaira: set hers to **Give time once a day**, 20 minutes.
3. Hub: **Computers > Parent code** for Study PC, keep the key for `oathtool --totp -b <key>` on the host.
4. Make sure no child has time: press **End now** for anyone under **Time left**, and log everyone out.
5. Keep an admin root shell open (Ctrl+Alt+F3 as `parent`), and follow the agent with `journalctl -fu lfs-agent` over SSH.

To switch user in GNOME: the top-right menu, the power button, **Switch User…**. This keeps the first child's session running in the background.

## Tests

| # | Do this | Expected |
|---|---|---|
| 1 | `sudo lfs-setup status` and `grep -c pam_lfs /etc/pam.d/gdm-password`. | Status lists `aisyah`, `kid` and `zuhaira` as children. Still 1 `pam_lfs` line. |
| 2 | Log in as aisyah. On the hub, approve **15 min**. | The hub's **Waiting for you** names Aisyah (not another child) 📸. Aisyah's desktop opens with `15m` in the top bar. |
| 3 | In Aisyah's session, **Switch User** and log in as zuhaira. On the hub, press **Not now**. | The hub shows Zuhaira waiting, and Aisyah under **Time left** 📸. After Not now, Zuhaira gets *"A parent said not now."* and the ask-again prompt. Aisyah is untouched (agent log has no lock for aisyah). |
| 4 | Press Enter to ask again as zuhaira, and approve **30 min**. | Zuhaira's desktop opens with `30m`. **Time left** lists Aisyah (about 14 min) and Zuhaira (30 min) separately 📸. `sudo lfs-agent status` shows both. |
| 5 | Wait 2 minutes in Zuhaira's session, then **Switch User** back to aisyah. | Aisyah's unlock goes straight in with her password (she has time; no waiting message). Her time went down by about 2 minutes while she was in the background. |
| 6 | Switch to zuhaira. Open the time menu, **Ask for more time > 15 minutes**. Give it on the hub. | The hub says *"Zuhaira asks for 15 min more on Study PC"*. Zuhaira gets one *More time* notification, and her time goes up by 15 minutes 📸. Aisyah's time doesn't change, and she gets no notification (check after switching to her). |
| 7 | While zuhaira is in front, press **End now** for **Aisyah** on the hub. Wait 90 s. | Zuhaira's desktop and time are untouched, and she sees no notification. When Aisyah is logged out, the screen stays on Zuhaira's desktop (or comes back to it within a few seconds, with *a login screen took the screen … switching back* in the agent log). Agent log: *ended* and lock for aisyah only, then her logout after the grace minute. `loginctl list-sessions` still has zuhaira, and no aisyah. |
| 8 | Log in as aisyah again (Switch User). | She waits for a parent again 📸. Press **Not now** and **Escape** to go back. |
| 9 | Log in as kid on the text console (Ctrl+Alt+F4) while zuhaira is logged in. Approve **15 min**. | The console waits for a parent; the hub names kid. After approval, kid's console shell opens. Three entries are never mixed up on the hub. Log kid out (`exit`). |
| 10 | Give kid **2 min** from the hub (`End now` first if kid still has time, then log in as kid with Switch User and approve with a custom 2 minutes). Stay on kid's desktop. | *Time is almost up* warnings reach kid only. At 0 kid's session locks and is logged out a minute later. Zuhaira's session and time carry on (`lfs-agent status`). |
| 11 | **Hub down:** press **End now** for Zuhaira on the hub and wait 90 s (she is logged out). Then stop the hub (`sudo systemctl stop lfs-hub`) and wait 15 s. Switch User to aisyah (no time). | Aisyah is asked for a parent code. A code from `oathtool` lets her in with 60 min. |
| 12 | Still hub down: Switch User to kid (no time). Type the **same** code as test 11, then a fresh one. | The same code is refused (*"That code didn't work"*). A fresh code works. |
| 13 | Still hub down: Switch User to zuhaira (no time). | Her own rule applies: she gets 20 min without a code (*once a day*). Aisyah and kid were asked for codes, so the rules are per child 📸. |
| 14 | Start the hub again and wait 15 s. | **Time left** shows all three children with the right minutes, given while the hub was away 📸. |
| 15 | Reboot the child VM with all three having time. After it starts, `sudo lfs-agent status`. | Each child's time is restored separately (each a little less than before the reboot), with no mix-up. |

## Results template

```markdown
# Several children on one computer: results

Run on <date> against v0.1.0 (<how installed>).

| # | Test | Result |
|---|---|---|
| 1 | Status lists three children | |
...

## Findings
```
