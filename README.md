# Linux Family Safety

Open source parental controls for Linux, built for the home network.

When a child logs in on an Ubuntu computer, the desktop stays locked until a parent approves from their phone, Linux PC or a web page, and picks how long: 15 minutes, 30 minutes, 1 hour, 2 hours, 3 hours, or a custom time. When time is up, the computer locks.

<p>
  <img src="docs/two-vm-results/02a-waiting.png" width="49%" alt="The login screen waiting for a parent to approve">
  <img src="docs/two-vm-results/04a-hub-card.png" width="49%" alt="The parent's hub page with a request and time choices">
</p>

- **Local first:** a small hub runs on any always-on Linux box at home (mini PC, Raspberry Pi, old laptop). No cloud account needed.
- **Hard to get around:** the login itself waits for approval, enforced by a root service on the child's computer. The console, `su`, SSH and the boot menu are covered too.
- **Phone notifications:** approve or say *Not now* straight from the notification, with time choices.
- **Works when the hub is down:** each child gets a rule: ask for a parent code from an authenticator app, a daily allowance, or no use.
- **Free software:** GPLv3, written in Rust.

> **Status:** v0.1.1. It is tested on Ubuntu 26.04 with GNOME ([two-VM test](docs/two-vm-results.md), [step 3 check](docs/step3-vm-results.md), [release check](docs/release-vm-results.md), [several children on one computer](docs/multi-child-vm-results.md)). Use it, and please [report problems](https://github.com/zulfadlisukarno/linux-family-safety/issues). Read the [FAQ](docs/faq.md) for what it does and doesn't block.

## How it works

1. The child types their password at the login screen. Instead of the desktop, the login screen waits for a parent.
2. A parent gets a notification on their phone or opens the hub's web page, and picks a time (or *Not now*).
3. The child's desktop opens. A top-bar icon shows the time left and has **Ask for more time**.
4. Warnings come before time runs out. Then the screen locks and the child is logged out.

<p>
  <img src="docs/two-vm-results/03b-menu.png" width="49%" alt="The time left in the child's top bar with the Ask for more time menu">
  <img src="docs/step3-vm-results/02-hub-down-asks-code.png" width="49%" alt="With the hub down, the login screen asks for a parent code">
</p>

See [docs/design.md](docs/design.md) for how it fits together.

## Quick start

You need an always-on Linux machine for the hub (x86_64 or 64-bit Raspberry Pi) and a child's computer with Ubuntu Desktop and its normal GNOME login screen (tested on 26.04; the package installs on 22.04 or newer). Download the files from the [latest release](https://github.com/zulfadlisukarno/linux-family-safety/releases/latest).

**1. The hub.** On the always-on machine:

```bash
sudo apt install ./lfs-hub_*_amd64.deb      # _arm64.deb on a Raspberry Pi
```

It prints the hub's links, a **setup code** and a **fingerprint**. On your phone, open `http://<hub address>:8080/` and install the hub's certificate, then open `https://<hub address>:8443/setup`, enter the setup code and create your parent account. Add each child with the user name they log in with.

**2. The child's computer.** The child needs a standard (not administrator) account.

```bash
sudo apt install ./linux-family-safety_*_amd64.deb
sudo lfs-setup add-child aisyah
```

The install prints a **boot menu password**. It is also saved in the hub, so you don't need to write it down.

**3. Pair them.** In the hub, open **Computers** and press **Get a pairing code**. On the child's computer run `sudo lfs-agent pair` and type the code.

**4. Phone notifications.** Open the hub on your phone, sign in and press **Turn on** on the **Phone notifications** card. On an iPhone, add the hub to the Home Screen first and turn it on from there (iOS 16.4 or newer). Notifications need internet; everything else stays on your network.

The full guide is [docs/hub.md](docs/hub.md). To take it off a computer: `sudo apt remove linux-family-safety` (the login files go back to how they were).

## Documentation

- [Hub guide](docs/hub.md): install, pairing, phone notifications, offline rules, security notes
- [FAQ](docs/faq.md): what it blocks, what it doesn't, common problems
- [Design](docs/design.md): how the parts fit together and why
- [Security policy](SECURITY.md): how to report a vulnerability
- [Contributing](CONTRIBUTING.md)

## Building from source

On Ubuntu 22.04 or newer, with Rust 1.93 or newer:

```bash
sudo apt install -y build-essential libpam0g-dev
cargo build --release
cargo test
packaging/build-deb.sh          # .deb files and the hub tarball in dist/
```

## Roadmap

Done in v0.1: the login gate, the parent hub and web app, pairing over HTTPS, *Ask for more time*, phone notifications, offline rules, hardening, and `.deb` packages for x86_64 and arm64.

Ideas for later: daily limits and schedules, other login screens (LightDM, SDDM), other distributions, a PPA and a container image for the hub. Tell us what you need in an [issue](https://github.com/zulfadlisukarno/linux-family-safety/issues).

## License

[GPL-3.0](LICENSE)
