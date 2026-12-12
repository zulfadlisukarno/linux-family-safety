# Contributing

Thanks for helping. Linux Family Safety is made by parents for parents, and every bug report, test on another distribution, translation or fix helps.

## Ways to help

- **Try it and report problems.** Use the [bug report](https://github.com/zulfadlisukarno/linux-family-safety/issues/new?template=bug_report.yml) form. Say which Ubuntu release, which login screen, and what you saw.
- **Suggest features.** Use the [feature request](https://github.com/zulfadlisukarno/linux-family-safety/issues/new?template=feature_request.yml) form. Explain the family situation behind it; that helps more than a solution.
- **Security problems** go through [SECURITY.md](SECURITY.md), never a public issue.
- **Code and docs.** For anything bigger than a small fix, open an issue first so we can agree on the approach.

## Building

On Ubuntu 22.04 or newer with Rust 1.93 or newer (`rustup`, or Ubuntu 26.04's `cargo`):

```bash
sudo apt install -y build-essential libpam0g-dev
cargo build
cargo test
```

`packaging/build-deb.sh` builds the `.deb` packages into `dist/`.

The workspace has these crates:

| Crate | What |
|---|---|
| `pam-lfs` | The PAM module that holds the login and talks to the agent. |
| `lfs-agent` | The root service on the child's computer: grants, timers, locking, hub sync. |
| `lfs-helper` | The child's top-bar icon and *Ask for more time*. |
| `lfs-hub` | The parent hub: web app, API, phone notifications. |
| `lfs-net` | Pairing, pinned TLS and parent codes, shared by agent and hub. |
| `lfs-proto` | Messages between the PAM module, agent and helper. |

[docs/design.md](docs/design.md) explains how they fit together.

## Testing on a real desktop

Changes to the PAM module, agent or packaging can lock you out of a computer. **Test in a virtual machine**, never on your own login. The VM guides in [docs/two-vm-test.md](docs/two-vm-test.md) and [docs/step3-vm-check.md](docs/step3-vm-check.md) show how. Keep a root shell open while testing PAM changes.

## Pull requests

- One topic per pull request, with a short description of what and why.
- CI must pass: `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, the build on Rust 1.93, and the package install test.
- Add or update tests for behaviour changes, and update the docs when what users see changes.
- Keep the minimum Rust version at the one Ubuntu ships (currently 1.93).
- By contributing you agree that your work is licensed under the [GPL-3.0](LICENSE).

## Code of conduct

Please be kind. This project follows the [Code of Conduct](CODE_OF_CONDUCT.md).
