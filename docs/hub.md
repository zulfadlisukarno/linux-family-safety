# The parent hub

The hub is the family's home base: parents use its web app to approve time, and children's computers ask it for time. Run it on any always-on Linux machine at home:

- a mini PC with Ubuntu or Debian (x86_64),
- a Raspberry Pi 4 or 5 with a 64-bit OS (aarch64),
- any other 64-bit Linux box with systemd.

It needs very little: a few MB of memory and disk.

## Install

Download from the [latest release](https://github.com/zulfadlisukarno/linux-family-safety/releases/latest): `lfs-hub_<version>_amd64.deb` for a mini PC or `lfs-hub_<version>_arm64.deb` for a Raspberry Pi. Check it against `SHA256SUMS` if you like (`sha256sum -c SHA256SUMS --ignore-missing`), then:

```bash
sudo apt install ./lfs-hub_*.deb
```

Upgrade the same way with a newer file; your data stays. `sudo apt remove lfs-hub` removes it and keeps the data; `sudo apt purge lfs-hub` deletes the data too.

**Without .deb packages** (other distributions with systemd): download `lfs-hub-<version>-<arch>.tar.gz`, then

```bash
tar xzf lfs-hub-*.tar.gz && cd lfs-hub-*/
sudo ./install.sh            # sudo ./install.sh --uninstall to remove
```

**From source** (Rust 1.93 or newer; Ubuntu 26.04's `cargo` package is enough): `packaging/build-deb.sh` builds both packages into `dist/`.

The package sets up a `lfs-hub` systemd service. It runs as an unprivileged, sandboxed user and keeps its database and certificates in `/var/lib/private/lfs-hub/`. It opens these ports in `ufw` if `ufw` is active:

| Port | What |
|---|---|
| 8443/tcp | The hub over HTTPS: the parent web app and the API for children's computers. |
| 8080/tcp | Plain HTTP, only to download the hub's certificate. Everything else redirects to HTTPS. |
| 5353/udp | mDNS, so children's computers find the hub by themselves. |

On first install it prints the links, an 8-digit **setup code** and the hub's **fingerprint** (like `AB12 CD34 EF56`).

## First run

1. Open `http://<hub address>:8080/` on your phone or computer and install the hub's certificate, following the steps on that page for your device. The hub makes its own small certificate authority, so no internet service is involved. Check that the fingerprint the page shows matches the one printed when you installed the hub.
2. Open `https://<hub address>:8443/setup`, enter the setup code and create your parent account. If you lose the code, run `sudo cat /var/lib/private/lfs-hub/setup-code` or check `journalctl -u lfs-hub`.
3. Under **Parents**, add the other parent if you like.
4. Under **Children**, add each child with the **user name they log in with** on their computers (for example `aisyah`).
5. Pair each child's computer (below).

## Pair a child's computer

1. On the child's computer, install the package from the [latest release](https://github.com/zulfadlisukarno/linux-family-safety/releases/latest) and make the child's account managed:
   ```bash
   sudo apt install ./linux-family-safety_*_amd64.deb
   sudo lfs-setup add-child aisyah
   ```
   The child's account must be a standard account, not an administrator. `lfs-setup status` shows what is set up; `sudo apt remove linux-family-safety` takes it all out again.
2. In the hub, open **Computers**, type a name such as `Study PC` and press **Get a pairing code**. The hub shows a 6-digit code, valid for 10 minutes.
3. On the child's computer run `sudo lfs-agent pair`. It finds the hub on the network (or asks for its address), shows the hub's fingerprint so you can check it, then asks for the code.

The computer is paired once the hub lists it. A code works once; 5 wrong tries cancel it. To unpair, press **Remove** in the hub, or run `sudo lfs-agent unpair` on the computer.

## On the child's computer

- After signing in, the child sees the time left in the top bar (for example `45m`). Its menu has **Ask for more time** with 15 minutes, 30 minutes and 1 hour. The request shows up on the hub's Home page, and the child gets a notification with the answer. One request at a time; after **Not now** the child can ask again after a minute. On desktops without a top-bar icon area (plain GNOME without the AppIndicator extension), `lfs-helper status` and `lfs-helper ask 30` do the same in a terminal.
- If a parent says **Not now** at the login screen, or nobody answers, the child can press Enter to ask again (up to 3 times per sign-in). After that the screen says *"No more asks for now. Ask again later."* and *"Press Escape to go back"*.
- When a parent presses **End now**, the child gets a notification saying so before the screen locks.
- Approved time survives a restart of the computer, and keeps running while it is off.

If the hub can't be reached when a child logs in, the computer follows that child's rule (see *When the hub can't be reached* below). A parent can always approve on that computer with `sudo lfs-agent approve <child> <minutes>`. When the hub is back, the computer tells it about time given while it was away within 10 seconds, so it shows under **Time left** and **End now** works for it. To end a child's time, use **End now** in the hub: `sudo lfs-agent revoke <child>` only ends it on that computer while the hub is down, because the hub's time comes back at the next sync.

On a phone, use the browser's *Add to Home screen* to open the hub like an app.

### Other ways in

The package also closes the usual ways around the login gate (`lfs-setup apply`, run when it is installed or upgraded). For children (members of `lfs-children`) only; parents and other accounts are not affected:

- **Text consoles** (Ctrl+Alt+F3) and **`su`** ask a parent the same way as the login screen.
- **SSH:** children are refused (`DenyGroups lfs-children` in `/etc/ssh/sshd_config.d/10-lfs.conf`).
- **Automatic login** is turned off if it was set for a child.
- **Guest sessions:** Ubuntu's login screen has none. LightDM's guest session is not covered; `lfs-setup` warns if it is on.
- **Boot menu:** a password on the GRUB boot menu (user `parent`), and no *recovery mode* entries, so nobody can start the computer into a root shell. Starting normally needs no password. The password is printed when the package is installed, and the hub keeps it under **Computers > Boot password** once the computer is paired. To leave the boot menu alone, set `BOOT_PASSWORD=no` in `/etc/default/linux-family-safety` before installing (or install with `sudo LFS_BOOT_PASSWORD=no apt install ...`). Set a firmware (BIOS/UEFI) password too, so the computer can't be started from a USB stick.
- If the computer stops reporting to the hub while a child is logged in (network unplugged, Wi-Fi off), the hub's **Home** page says so and phones with notifications on get *"Study PC stopped reporting"*. Time already given still runs out on the computer. A normal shutdown doesn't warn.
- **Clock:** if the computer's clock is more than 2 minutes off the hub's, **Computers** says so. Setting the clock back can't add time: saved time never comes back as more than was left, and the once-a-day time isn't given again after the clock went back.

Children can't stop Family Safety: the agent runs as root, restarts if it stops, and if it isn't running the login screen refuses children rather than letting them in.

## When the hub can't be reached

The hub might be switched off, or the Wi-Fi down. Under **Children**, choose for each child what their computers do then:

- **Ask for a parent code** (the default). The login screen says it can't reach the hub and asks for a parent code. Type the code from your authenticator app and the child gets the minutes you set. Pressing Enter without a code waits for a parent to approve on the computer instead.
- **Give time once a day, then ask for a code.** The first login of the day on each computer gets the minutes without a code; after that it asks for a code.
- **Don't let them log in** until the hub is back. Time already given still counts.

The minutes are 60 by default. Each computer keeps a copy of these rules, fetched from the hub every 30 seconds, so they work while the hub is down. A computer that has never reached the hub (just paired, still offline) waits for a parent to approve on it.

**Set up parent codes once per computer:** under **Computers**, press **Parent code** next to the computer and scan the QR code with an authenticator app on your phone (Aegis, Google Authenticator, Microsoft Authenticator, 2FAS, …). The app shows a new 6-digit code every 30 seconds and needs no internet. Each parent can scan it on their own phone.

- Each code works once. After 5 wrong codes in a row, code entry stops for 5 minutes.
- Codes depend on the time, so the computer's clock must be right to within a minute. Ubuntu sets it automatically.
- If a child may have seen the QR code or the key under it, press **Make a new code** on that page and scan the new one. The computer gets it the next time it reaches the hub.

## Phone notifications

The hub can tell your phone (or a desktop browser) when a child is waiting, even when the hub page is closed. The notification has two buttons: **Give 30 min** (or the amount the child asked for) and **Not now**. Tap the notification itself to open the hub with all the time choices.

To turn them on, open the hub on the phone, sign in, and press **Turn on** on the **Phone notifications** card on **Home**, then **Send a test**. Do this once on each phone or browser; each parent gets notifications on the devices they turned on.

- **Android (Chrome, Firefox, Edge):** works in the browser. Install the hub's certificate first (*First run*, step 1), because browsers only allow notifications on pages they fully trust.
- **iPhone and iPad:** needs iOS 16.4 or later. Install the hub's certificate and turn on full trust for it (*Settings > General > About > Certificate Trust Settings*). Then open the hub in Safari, use *Share > Add to Home Screen*, open the hub from the new icon, and press **Turn on** there.
- **Linux, Windows or Mac desktop:** works in Chrome, Firefox and Edge once the certificate is installed. The browser must be running to show notifications.

How it works: notifications travel through the phone maker's push service (Google for Android Chrome, Mozilla for Firefox, Apple for iPhone), so **the hub and the phone both need internet** for them. Everything else stays on your network. The content (child, computer, amount) is encrypted on the hub for that one phone, so the push service can't read it; it only sees that a message went to a phone, and when. Notifications expire after 5 minutes, so an old request doesn't pop up hours later. Pressing **Give** or **Not now** in the notification only works while the phone can reach the hub on your home network.

If a notification never arrives: check that **Send a test** works, that notifications for the browser aren't silenced in the phone's settings, and that battery saving isn't stopping the browser. Press **Turn off** on the card to stop notifications on that device.

## Reaching the hub from outside home (optional)

The hub is made for your home network. To open it from anywhere, you can put it behind a tunnel such as [Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/), with `cloudflared` running on the hub machine:

1. Save the hub's certificate authority where `cloudflared` can read it:
   ```bash
   sudo mkdir -p /etc/cloudflared
   curl -s http://localhost:8080/ca.pem | sudo tee /etc/cloudflared/lfs-hub-ca.pem
   ```
2. Add a route for your hostname (for example `family.example.com`) to `https://localhost:8443`. Under the route's TLS settings, set **CA Pool** to `/etc/cloudflared/lfs-hub-ca.pem` (in `config.yml`: `originRequest: { caPool: /etc/cloudflared/lfs-hub-ca.pem }`). Without it the tunnel answers *502*, because `cloudflared` doesn't trust the hub's own certificate. Don't set an HTTP Host header override: the hub refuses form posts whose origin doesn't match.
3. Open the hub at the new address. Browsers see the tunnel's public certificate, so nothing needs installing. Press **Turn on** for phone notifications again there: they belong to the address you turned them on from. With the public address, **Give** and **Not now** in a notification work away from home too.

Children's computers keep using the hub on your network; the tunnel changes nothing for them. This puts the parent sign-in on the internet: use long passphrases, and preferably put an access check in front (for example Cloudflare Access with a one-time code to the parents' email). The hub locks a user name for 5 minutes after 5 wrong passphrases.

## Using it

The **Home** page updates by itself every few seconds:

- **Waiting for you:** a child is at the login screen, or asks for more time from their desktop (*"Aisyah asks for 30 min more on Study PC"*). Pick 15 min, 30 min, 1 hour, 2 hours, 3 hours, type a custom number of minutes, or press **Not now**. For a request for more time, the amount the child asked for comes first, as **Give 30 min**.
- **Time left:** children using time right now. Add 15 min, 30 min or 1 hour, or press **End now**.

Time belongs to the child, not the computer: 30 minutes approved on the study PC also covers the lounge PC.

## Upgrade and remove

Install a newer `.deb` the same way to upgrade; data and settings stay. On the hub, `sudo apt remove lfs-hub` keeps the data and `sudo apt purge lfs-hub` deletes it. On a child's computer, `sudo apt remove linux-family-safety` takes Family Safety out of the login services, SSH and the boot menu; `purge` also deletes the pairing, saved time and the `lfs-children` group (the children's accounts stay).

## Security notes

- Passphrases are stored with Argon2id. Session cookies are `Secure`, `HttpOnly` and `SameSite=Strict`, so they never travel over the plain-HTTP certificate page. After 5 wrong passphrases a user name is locked for 5 minutes.
- Forms only work from the hub's own pages (same-origin check), and pages send a strict Content Security Policy.
- All traffic uses HTTPS with the hub's own certificate authority. Its private key never leaves the hub (`ca.key`, readable only by the service). The site certificate is renewed automatically.
- Pairing uses SPAKE2 with the 6-digit code, so someone on the network who sees the exchange learns nothing they can guess offline, and a fake hub can't pass the check without the code. The code also confirms the hub's certificate, so the computer then trusts only that certificate.
- Each paired computer gets its own random key, stored hashed on the hub and readable only by root on the computer (`/etc/lfs/agent.json`). Removing a computer revokes its key.
- Phone notifications are encrypted for each phone (Web Push, RFC 8291) and signed with the hub's own VAPID key, stored in its database. A push service that rejects a phone's subscription as gone makes the hub forget it.
- Parent codes are standard TOTP (RFC 6238, SHA-1, 6 digits, 30 seconds) with a random 160-bit secret per computer. The hub keeps it in its database; the computer keeps it, with the rules, in `/var/lib/lfs-agent/offline.json`, readable only by root. Pairing again or `lfs-agent unpair` removes that file.
- The hub is meant for your home network. Don't forward its ports from the internet.

## API for children's computers

Used by `lfs-agent` over HTTPS. Pairing calls need no key; every other call sends `Authorization: Bearer <computer key>`.

| Call | Purpose |
|---|---|
| `POST /api/v1/pair/start` `{"msg":"…"}` | Pairing, step 1: the agent's SPAKE2 message. Answers the hub's message and its proof. Counts one try against the code. |
| `POST /api/v1/pair/finish` `{"session":"…","proof":"…","hostname":"…"}` | Pairing, step 2: the agent's proof. Answers the computer's key and name. |
| `POST /api/v1/device/login` `{"child":"aisyah","service":"gdm-password"}` | Ask for time. Answers `granted` (with `remaining_secs`), `pending` (with `request_id`) or `unknown_child`. |
| `POST /api/v1/device/more` `{"child":"aisyah","minutes":30}` | The child asks for more time from their desktop. Answers `pending` (with `request_id`) or `unknown_child`. |
| `GET /api/v1/device/requests/{id}?wait=20` | Wait up to `wait` seconds (max 30) for the parent. Answers `pending`, `granted`, `denied`, `cancelled` or `expired`. |
| `POST /api/v1/device/requests/{id}/cancel` | The child gave up waiting. |
| `POST /api/v1/device/status` `{"logged_in":["aisyah"],"clock":1765500000}` | Every 10 seconds: children logged in and the computer's clock. `"stopping":true` when it shuts down; `"recovery_password"` once, when the hub answers `"want_recovery_password":true`. Answers the hub's time as `now`. |
| `GET /api/v1/device/offline` | What to do when the hub can't be reached: `{"code_secret":"<base32>","children":[{"child":"aisyah","mode":"code","minutes":60}]}`. `mode` is `code`, `daily` or `block`. |
| `GET /api/v1/device/grants` | Time left for every child, for enforcement. |
| `POST /api/v1/device/local-grant` `{"child":"aisyah","remaining_secs":900}` | Time a parent approved on the computer while the hub was out of reach. The hub keeps whichever end is later. |

A request that nobody has polled for 45 seconds expires and leaves the dashboard.
