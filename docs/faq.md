# FAQ

## What does it do?

It holds a child's login until a parent approves and picks how long, then locks the computer and logs the child out when the time is up. Parents approve from the hub's web page or a phone notification. Children can ask for more time from their desktop. See the [hub guide](hub.md) for everything it does.

## What does it block?

For accounts in the `lfs-children` group (the ones you add with `lfs-setup add-child`):

- **The login screen** (GDM: password, fingerprint, smart card and automatic login) waits for a parent.
- **Text consoles** (Ctrl+Alt+F3) and **`su`** to a child's account wait for a parent too.
- **SSH** logins as a child are refused.
- **Automatic login** for a child is turned off.
- **The boot menu** gets a password, and *recovery mode* entries are removed, so nobody can start a root shell from GRUB. Starting normally needs no password.
- **Time running out:** warnings first, then the screen locks and the child is logged out. Logging in again waits for a parent.
- **Stopping the service:** the agent runs as root and restarts itself. If it isn't running, the login screen refuses children rather than letting them in.
- **Changing the clock:** setting it back doesn't give more time.

Parents and other accounts are not affected.

## What doesn't it block?

Be clear about these before you rely on it:

- **No web filtering.** It controls *how long* a child can use the computer, not *what* they do while logged in. Pair it with a DNS filter (for example on your router, or Pi-hole) if you want that.
- **Administrator accounts.** A child with `sudo` can remove it. Children must have standard accounts; `lfs-setup add-child` warns if the account is an administrator.
- **Starting from a USB stick, or opening the computer.** Anyone with physical access can boot another system or take the disk out. Set a firmware (BIOS/UEFI) password and turn off booting from USB to make that harder.
- **Other login screens.** It is built and tested for Ubuntu's GDM. LightDM (and its guest session), SDDM and others are not covered yet.
- **Other computers, phones and consoles.** Only Linux computers with the package installed and paired.
- **Scheduled jobs.** When time is up, all the child's programs are ended. But a child can schedule a program with `crontab` or `at` while logged in, and it runs later without a desktop and without approval. To stop that, add the children to `/etc/cron.deny` and `/etc/at.deny`.
- **Another adult's account.** If a child knows a parent's password, they can log in as that parent.

## Does it need internet?

No. The hub and the children's computers talk over your home network only. The exception is phone notifications, which go through the phone maker's push service, encrypted so that service can't read them. Without internet you can still approve from the hub's web page on your network.

## What happens when the hub is off?

Each child has a rule, set under **Children** in the hub: ask for a parent code from an authenticator app (the default), give a set time once a day, or no use until the hub is back. A parent can also approve on the computer itself with `sudo lfs-agent approve <child> <minutes>`. See [When the hub can't be reached](hub.md#when-the-hub-cant-be-reached).

## Which systems does it run on?

- **Children's computers:** Ubuntu Desktop with GNOME, x86_64 or arm64. Tested on Ubuntu 26.04; the package installs on 22.04 or newer.
- **The hub:** any 64-bit Linux with systemd (x86_64 or aarch64), such as a mini PC with Ubuntu or Debian, or a Raspberry Pi 4 or 5 with a 64-bit OS. A `.deb` for Debian and Ubuntu, a tarball for the rest.
- **Parents:** any recent browser. Phone notifications work on Android (Chrome, Firefox, Edge), iPhone and iPad with iOS 16.4 or newer (from the Home Screen), and desktop browsers.

## Can several children share one computer?

Yes. Run `sudo lfs-setup add-child` for each child and add each one under **Children** in the hub; pair the computer once. Each child waits for approval, gets their own time, warnings and *Ask for more time*, and their time covers them on every paired computer. With GNOME's *Switch User*, two children can be logged in at once: the one in the background keeps using their time, and when it ends only their session locks and logs out. The child in front may see the screen flicker for a second. Parent codes work for any child, once each; the hub-down rule is set per child. Tested with three children: [results](multi-child-vm-results.md).

## Can I run the hub on the child's computer?

It works, but don't: a child who can switch that computer off also switches off the hub. Use a separate always-on machine.

## I lost the boot menu password

Paired computers send it to the hub: open **Computers > Boot password**. It is also in `/etc/lfs/recovery-password` on the computer (root only). The user name is `parent`.

## The login screen says *"Sorry, password authentication didn't work"*

That is GDM's own message after a login is refused, for example after *"No more asks for now"*. Press Escape and log in again later, or approve from the hub first.

## How do I remove it?

`sudo apt remove linux-family-safety` puts the login files, SSH settings and boot menu back the way they were. `sudo apt purge linux-family-safety` also deletes the pairing, saved time and the `lfs-children` group. The children's accounts stay.

## I found a security problem

Please don't open a public issue. See [SECURITY.md](../SECURITY.md).
