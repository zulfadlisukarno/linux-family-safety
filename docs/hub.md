# The parent hub

The hub is the family's home base: parents use its web app to approve time, and children's computers ask it for time. Run it on any always-on Linux machine at home:

- a mini PC with Ubuntu or Debian (x86_64),
- a Raspberry Pi 4 or 5 with a 64-bit OS (aarch64),
- any other 64-bit Linux box with systemd.

It needs very little: a few MB of memory and disk.

> **Status (step 2, part 1):** the hub, its parent web app and the API for children's computers are done. Computers don't connect to it yet (that comes in part 2, along with HTTPS and pairing with a short code), so for now use it on your home network only.

## Install

**From a GitHub build:** open the repo's *Actions* tab, choose the latest successful *CI* run and download `lfs-hub-x86_64` (mini PC) or `lfs-hub-aarch64` (Raspberry Pi). On the hub machine:

```bash
unzip lfs-hub-*.zip -d lfs-hub && cd lfs-hub
chmod +x install.sh lfs-hub
sudo ./install.sh
```

**From source:**

```bash
cargo build --release -p lfs-hub
sudo ./packaging/hub/install.sh
```

The installer sets up a `lfs-hub` systemd service. It runs as an unprivileged, sandboxed user and keeps its database in `/var/lib/private/lfs-hub/`. On first install it prints a link and an 8-digit **setup code**.

## First run

1. Open `http://<hub address>:8080/setup` on your phone or computer.
2. Enter the setup code and create your parent account. If you lose the code, run `sudo cat /var/lib/private/lfs-hub/setup-code` or check `journalctl -u lfs-hub`.
3. Under **Parents**, add the other parent if you like.
4. Under **Children**, add each child with the **user name they log in with** on their computers (for example `aisyah`).
5. Under **Computers**, add each child's computer. You get a key to give to that computer's agent. Part 2 replaces this key with pairing by code.

On a phone, use the browser's *Add to Home screen* to open the hub like an app.

## Using it

The **Home** page updates by itself every few seconds:

- **Waiting for you:** a child is at the login screen. Pick 15 min, 30 min, 1 hour, 2 hours, 3 hours, type a custom number of minutes, or press **Not now**.
- **Time left:** children using time right now. Add 15 min, 30 min or 1 hour, or press **End now**.

Time belongs to the child, not the computer: 30 minutes approved on the study PC also covers the lounge PC.

## Upgrade and remove

Run the installer again with a newer build to upgrade; your data stays. `sudo ./install.sh --uninstall` removes the service and keeps the data.

## Security notes

- Passphrases are stored with Argon2id. Session cookies are `HttpOnly` and `SameSite=Strict`. After 5 wrong passphrases a user name is locked for 5 minutes.
- Forms only work from the hub's own pages (same-origin check), and pages send a strict Content Security Policy.
- Computer keys are stored hashed. Removing a computer revokes its key.
- Traffic is plain HTTP until part 2 adds HTTPS with a local certificate authority. Until then, keep the hub on your home network and don't forward its port from the internet.

## API for children's computers

Used by the agent (part 2). Every call sends `Authorization: Bearer <computer key>`.

| Call | Purpose |
|---|---|
| `POST /api/v1/device/login` `{"child":"aisyah","service":"gdm-password"}` | Ask for time. Answers `granted` (with `remaining_secs`), `pending` (with `request_id`) or `unknown_child`. |
| `GET /api/v1/device/requests/{id}?wait=25` | Wait up to `wait` seconds (max 30) for the parent. Answers `pending`, `granted`, `denied`, `cancelled` or `expired`. |
| `POST /api/v1/device/requests/{id}/cancel` | The child gave up waiting. |
| `GET /api/v1/device/grants` | Time left for every child, for enforcement. |

A request that nobody has polled for 45 seconds expires and leaves the dashboard.
