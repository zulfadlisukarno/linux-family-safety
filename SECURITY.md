# Security policy

Linux Family Safety is a security tool: if a child can get around it, that is a security bug. Reports are very welcome.

## Reporting a vulnerability

Please report privately, not in a public issue:

1. Open the repository's [**Security** tab](https://github.com/zulfadlisukarno/linux-family-safety/security) and press **Report a vulnerability** (GitHub private vulnerability reporting).
2. Describe what you did, what you expected and what happened, and the versions (`dpkg -l linux-family-safety lfs-hub`, Ubuntu release).

You should get a reply within 7 days. This is a volunteer project, so fixes may take a little longer; we will keep you updated and credit you in the release notes unless you'd rather not be named.

## What counts

- A child account (standard user, in `lfs-children`) logging in or keeping a session without a parent's approval, or getting more time than given.
- Getting around the hub's sign-in, pairing, or the certificate pinning between computers and the hub.
- Reading or changing another family's data, parent codes or the boot menu password.
- Anything that lets someone on the home network take over the hub or a child's computer.

Limits already listed in the [FAQ](docs/faq.md#what-doesnt-it-block) (administrator children, booting from USB, no web filtering, other login screens) are known and don't need a private report. Ideas to close them are welcome as issues.

## Supported versions

Only the latest release gets security fixes.
