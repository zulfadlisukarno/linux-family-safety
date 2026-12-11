# Linux Family Safety

Open source parental controls for Linux, built for the home network.

When a child logs in on an Ubuntu computer, the desktop stays locked until a parent approves from their phone, Linux PC or a web page, and picks how long: 15 minutes, 30 minutes, 1 hour, 2 hours, 3 hours, or a custom time. When time is up, the computer locks.

- **Local first:** a small hub runs on any always-on Linux box at home (mini PC, Raspberry Pi, NAS). No cloud account needed.
- **Hard to get around:** the login itself waits for approval, enforced by a root service on the child's computer.
- **Free software:** GPLv3, written in Rust.

> **Status:** step 2 (first working version on the home network) is done and [tested on Ubuntu 26.04](docs/two-vm-results.md): the login lock, the [parent hub](docs/hub.md), pairing over HTTPS, and children asking for more time from their desktop. Next is step 3: phone notifications and hardening. Not ready for real use yet. See [docs/design.md](docs/design.md) for how it all fits together.

## Roadmap

1. Design and login-gate spike on Ubuntu 26.04
2. First working version on the home network
3. Phone and desktop notifications, hardening
4. Packages (`.deb`, PPA, container image) and docs

## Building

```bash
sudo apt install -y build-essential libpam0g-dev
cargo build --release
cargo test
```

## Contributing

Ideas and feedback on the design are very welcome. Please open an issue.

## License

[GPL-3.0](LICENSE)
