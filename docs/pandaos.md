# PandaOS

**Settings → Connections → PandaOS** sets up agent-ready PandaOS (NixOS) boxes and self-hosted
`boat` microVM servers and connects them to PandaCode. Facts and commands follow PandaOS `v0.2.0` by
default (pinned tag, commit `3756311`), and the pinned post-`v0.2.0` commit `50bf8e0` when T3 Code
Connect or Direct T3 Code is enabled (see [Pinned PandaOS revision](#pinned-pandaos-revision)).
Storage, locking, validation parity, IPC commands, probes, tests and CI are in [PandaOS storage,
validation and tests](pandaos-validation.md).

## Quick Start: Which Setup Should I Pick?

Open **Settings → Connections → PandaOS → New setup wizard**. Choose the row that matches the
machine or service you have now.

| If you have… | Choose… | Before you start |
| --- | --- | --- |
| A running PandaOS box | **Connect an existing box** | Have access to the box and credentials for the connections you want. |
| A hosted server you can erase | **Install on a remote server** | Use an x86_64 UEFI server and your SSH public key. SSH + kexec needs root access and enough RAM. Virtual ISO needs a provider console. |
| A PC you can boot yourself | **Install from USB / ISO** | Use an x86_64 UEFI PC, a USB stick you can erase and GitHub CLI to verify the ISO. The install also erases the disk you confirm. |
| A running self-hosted `boat` API | **Connect a self-hosted boat server** | Have its HTTPS URL and API key. Use GitHub CLI to verify the client. |

### Configure → Walkthrough → Launch agent

1. **Configure.** Pick a profile and access options, then enter the required SSH or API details.
   Test reachability where offered. For server installs, enter a domain and choose a trust model.
2. **Walkthrough.** Choose your OS under **This computer** where offered. Follow the steps in
   order and tick them as you finish. Step labels tell you where to run each command.
3. **Launch agent** is optional. Preview the instructions or open them unsent with **Review in chat**.
   The agent verifies completed steps and still waits for disk confirmation. See [Setup agent](#setup-agent).

## The hub

The status panel shows the route and live status. Sign in with GitHub for [PandaCode
Connect](remote-access.md), then copy the device code and complete sign-in on GitHub.

**Connected computers** shows devices on your Connect account. **Saved setups** lets you
reopen a checklist, launch an agent or remove the saved entry while keeping the box and keys.
Removal failures appear inline on the affected card. Replacing an unsaved draft asks for
confirmation. Escape cancels a confirmation first. Closing Settings keeps your draft.

## Connect to PandaOS (your server's own relay)

A PandaOS server can run its own PandaCode relay. **Connect to PandaOS** (the **PandaOS relay**
card under the status panel) switches this computer from PandaCode Connect (GitHub) to that
relay, and you approve the connection in your browser.

**No published PandaCode or PandaOS release has own-relay support yet.** Today it needs a custom
PandaCode build on both the server and this computer, and a PandaOS revision with relay support on
the server: see [Custom builds today](#custom-builds-today).

### Before you start

**Each server needs a one-time setup, done from the dialog** ([Set up this
server](#set-up-this-server) below): PandaCode adds its own SSH key for your user and turns on the
server's own relay, then you connect and approve in the browser. On a server that takes passwords
over SSH, every step is a click. **PandaOS's SSH accepts keys only by default**, so on such a server
there is one step on the server itself, once: the dialog shows the one command that adds PandaCode's
key, and you paste it in the server's console (your provider's web console, or a screen on the box).
To skip even that on a server you are still installing, pass PandaCode's public key (the line the
dialog shows) to the installer: `panda-install --ssh-key "ssh-ed25519 AAAA… pandacode"`. Everything
else stays in the dialog. You need:

- the server's address, and your user's password on it, for `sudo` (PandaOS's own account is
  `panda`). It signs you in over SSH only on a server that takes passwords there;
- a server on a PandaOS revision with relay support and a PandaCode build with relay support. No
  published release has them yet: see [Custom builds today](#custom-builds-today). The setup checks
  this first and changes nothing when the server is not ready;
- for HTTPS instead of SSH, a public address on the server
  (`services.panda-relay.publicHost = "relay.example.com";`), and each new device approved on the
  server (see [step 4b](#4b-over-https-approve-with-a-code)).

Prefer a terminal? Use [Advanced: set up by hand](#advanced-set-up-by-hand). The relay on the server, its options and its commands are in
[The server's own relay → The relay on the server](pandaos-relay.md#the-relay-on-the-server), and
the security model in [Security of the self-hosted
relay](pandaos-relay.md#security-of-the-self-hosted-relay).

### Set up this server

1. Open Settings → Connections → PandaOS → **Connect to PandaOS**. Keep **SSH (recommended)**,
   enter the server's **Host** (keep **User** `panda`, or pick a **Saved PandaOS server**), and
   choose **Set up this server…** under the fields.
2. **Check the server's SSH host key** the first time. The dialog shows the fingerprint of the key
   the server sent; compare it with the one the server shows in its desktop menu **PandaCode Connect
   › SSH host key fingerprint** (or your provider's console), then choose **Trust and continue**
   (the same check reads **Trust and connect** when it comes up while connecting). A
   matching fingerprint proves you reached your server and not someone intercepting the connection,
   so PandaCode never trusts a key on its own. Details: [Trusting the server's SSH host
   key](#trusting-the-servers-ssh-host-key). The setup then goes on by itself.
3. Type your **password** for that user on the server and choose **Set up server**. It is for
   `sudo`; PandaOS's SSH accepts keys only by default, so it signs in with it only on a server that
   also takes passwords over SSH. Three steps follow, each ticked off as it finishes (screen readers
   hear each one):
   1. **Add PandaCode's SSH key for your user.** PandaCode makes its own ed25519 key once (in its
      app data, used only for PandaOS servers) and appends it to `~/.ssh/authorized_keys` on the
      server. It signs in with this computer's own SSH keys when they already work; otherwise with
      your password, if the server takes one over SSH. **On a keys-only server (PandaOS's default)
      this is the one step you do on the server:** the dialog says **This server accepts SSH keys
      only** and shows the command that adds PandaCode's key, with a **Copy** button; paste it in
      the server's console as the same user, then choose **Set up server again**. Running the
      setup again never adds the key twice.
   2. **Check the server's PandaCode supports its own relay** (`panda-connect own-relay check`).
   3. **Turn on the server's own relay** (`sudo panda-connect own-relay on`, with your password for
      sudo). The server rebuilds, which can take several minutes; the dialog shows the step the
      server is on. The rebuild runs apart from the SSH connection (a transient systemd unit), so
      if the connection drops it still finishes; choose **Set up server again** later and it says
      the relay is on. Already on, it says so and changes nothing. If the server prints a note
      that matters now (your SSH user is not one of the relay's connect users and was not added,
      say), the dialog shows it at this step.
4. When the dialog says the server runs its own relay, choose **Continue**, then **Switch and open
   browser** and approve in the browser ([Connecting, step by step](#connecting-step-by-step)).
5. **Grant** on the Done step gives this computer access on the server: choose **Control** (follow
   and steer the server's existing tasks and answer their approvals) or **Full** (also start new
   tasks there, under **Run on**), then **Grant Control** / **Grant Full**. It runs the root command
   `sudo panda-connect grant <device-id> control` (or `full`) over SSH for you, with the password
   you typed.

Your password is typed once and kept only in the dialog's memory until it closes: it is never
saved, never put on a command line or in the environment, never logged, and never shown. It goes
only to `ssh`'s own password prompt and to `sudo` on its standard input. Already set up? **Skip:
it's already set up** goes straight to connecting.

What the setup's messages mean:

| Message | What to do |
|---|---|
| **Enter your password for the server** | This computer's SSH keys were not accepted: type the password once, PandaCode adds its own key. |
| **The server didn't accept that password** | Check the password and the user (PandaOS's own account is `panda`). |
| **This server accepts SSH keys only** | The server never takes a password over SSH (PandaOS's default). The dialog shows the one command that adds PandaCode's key, with a **Copy** button: paste it on the server's console (your provider's web console, or a screen on the box) as the same user, then choose **Set up server again**. On a server you are still installing, `panda-install --ssh-key '<that key>'` adds it instead, with no console step. |
| **sudo didn't accept the password** / **sudo needs your password** | sudo asks for your own password on the server: type it again. |
| **This user can't run root commands on the server** | Use the server's own account `panda`, or do the root steps by hand ([Advanced](#advanced-set-up-by-hand)). |
| **The server's PandaCode needs a newer build** | Nothing was changed. Give the server a PandaCode with own-relay support ([Running a newer PandaCode on the server](pandaos-relay.md#running-a-newer-pandacode-on-the-server), linked from the dialog), then set up again. |
| **This server's PandaOS has no own relay yet** | Nothing was changed: `panda-connect` has no `own-relay` command. Point the server at a PandaOS revision with relay support ([Custom builds today](#custom-builds-today)). |
| **Turning on the server's relay failed** | If the rebuild failed before switching, the server put its earlier `extra.nix` back. Read the message, fix it, then try again. |
| **The server hasn't seen this computer yet** (Grant) | The server grants only a computer that has reached its PandaCode host over the relay. Grant reaches it first, but the host didn't answer (it may still be starting). Make sure the server is on, wait a moment, then choose Grant again. If it still says so, choose the server under Run on once, then Grant again, or run the grant command on the server. |

Every SSH connection the setup makes refuses an unknown or changed host key (it never accepts a new
one by itself); the dialog's host-key check runs first. How it works inside: [IPC → Set up this
server](ipc.md#set-up-this-server).

### Advanced: set up by hand

The same one-time setup from a terminal on this computer or on the server, or the server's console
(your provider's web console, or a screen on the box). Skip any step you have already done.

1. **Turn on the server's own relay.** No published release can do this yet. First point the
   server at a PandaOS revision with relay support and a PandaCode package with relay support, and
   use a custom build on this computer ([Custom builds today](#custom-builds-today)). Do not add
   the relay setting to `/etc/pandaos/extra.nix` by hand on a released PandaOS: that release has
   no such option, so `nixos-rebuild` fails (`The option 'services.pandacode-host.relay' does not
   exist`). Then, on the server, choose **PandaCode Connect › Turn on own relay** in its desktop
   menu, or run `sudo panda-connect own-relay on` in a shell there (the menu and **Set up this
   server** run the same command). It checks that the server's PandaCode build supports the own
   relay, adds `services.pandacode-host.relay = "self";` to `/etc/pandaos/extra.nix` and rebuilds;
   if the rebuild fails, it puts the earlier `extra.nix` back. If `panda-connect` has no `own-relay`
   command, the server is still on a PandaOS without relay support: go back to [Custom builds
   today](#custom-builds-today). Details and the by-hand way: [Turning on the server's own
   relay](#turning-on-the-servers-own-relay).
2. <a id="add-an-ssh-key"></a>**Give this computer an SSH key the server accepts** (a terminal, or
   the server's console):
   - On this computer, run `ssh-keygen -t ed25519` if `~/.ssh/id_ed25519` does not exist (an agent
     such as `ssh-agent` or 1Password is fine too). Or use PandaCode's own key: **Set up this
     server** shows its public line when the server takes no password.
   - Put its public key on the server for your user: pass it to the installer with
     `panda-install --ssh-key "ssh-ed25519 AAAA… you@laptop"` (the wizard's remote-install
     walkthrough does this), or on a running server append it to `~/.ssh/authorized_keys` from a
     session that already works (another computer's SSH key, or the server's console). PandaOS
     accepts SSH keys only, never passwords, so `ssh-copy-id` cannot add one.
   - Your SSH user must be in the server's `panda-connect` group. `panda` is by default; add others
     with `services.panda-relay.connectUsers = [ "panda" "alice" ];` and rebuild.
3. **Check the server's host key fingerprint** (once per server, on its console). On the server,
   open the desktop menu **PandaCode Connect › SSH host key fingerprint** (or run
   `panda-connect info`) and compare it with the fingerprint the dialog shows. On an older PandaOS
   without that menu entry or `panda-connect info`, run
   `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` there instead.
4. **Grant this computer access** after the browser approval: `sudo panda-connect grant <device-id>
   control` (or `full`) on the server, or its desktop menu **PandaCode Connect › Change device
   access** (step 6 below).

**Each time you connect**: open the dialog, enter the server's address and approve the request in
the browser. Over HTTPS, each new device must also be approved on the server (step 4b). The steps
are in [Connecting, step by step](#connecting-step-by-step).

### Custom builds today

No published PandaCode or PandaOS release has own-relay support yet, so both ends need a custom
build:

- **The server's PandaOS:** a revision that has `components/pandacode-host/relay.nix` (the
  `services.pandacode-host.relay` option and `panda-relay.service`) and the `panda-connect
  own-relay` command. No published PandaOS revision has them yet: not `v0.2.0`, not the `release`
  branch the installed flake tracks, not `main`, and not the T3 Code build the wizard pins. They
  exist only as unpublished work in the PandaOS source tree. Publish that work to a branch you
  control (a fork, say `github:<you>/pandaos/<branch>`), then point the server's flake at it, on
  the server:

  ```sh
  sudo panda-update hold   # the daily update accepts only signed release commits
  sudo sed -i 's|^\( *inputs\.pandaos\.url = \).*|\1"github:<you>/pandaos/<branch>";|' /etc/pandaos/flake.nix
  grep 'inputs.pandaos.url' /etc/pandaos/flake.nix   # check the line changed
  sudo nix flake update pandaos --flake /etc/pandaos
  sudo nixos-rebuild switch --flake /etc/pandaos#pandaos
  ```

  `panda-connect own-relay` then exists, and the relay option evaluates. To go back to the release
  channel, first remove `services.pandacode-host.relay` from `extra.nix` (the released PandaOS has
  no such option), set the URL back to `github:AICodeKing/pandaos/release`, run the same `nix
  flake update` and rebuild, then `sudo panda-update unhold`.
- **This computer:** a PandaCode build with the **Connect to PandaOS** card (Settings →
  Connections → PandaOS), built from source as in the README's
  [Build from source](../README.md#build-from-source).
- **The server's PandaCode:** a PandaCode package whose `pandacode serve` supports `--device-json` and
  `--relay-token-file` (the relay signs the server's own host in with them). Until PandaOS's own
  pin moves, set `services.pandacode-host.package` to such a build in the same
  `/etc/pandaos/extra.nix`, as [Running a newer PandaCode on the
  server](pandaos-relay.md#running-a-newer-pandacode-on-the-server) shows. With a package that lacks them, the relay units refuse to start and say why
  (`pandacode-relay-check`).

### Turning on the server's own relay

The relay runs only on PandaOS revisions that have `components/pandacode-host/relay.nix` (none is
published yet: point the server at one first), with the server package from [Custom builds
today](#custom-builds-today). On any other PandaOS, both ways below fail: the command does not
exist, and the setting makes `nixos-rebuild` fail because the option does not exist.

**One step (recommended).** On the server, choose **PandaCode Connect › Turn on own relay** in the
desktop menu (shown while the relay is off), or run this in a shell there:

```sh
sudo panda-connect own-relay on
```

It does everything below for you, in three steps it prints as it goes:

1. It checks that the server's PandaCode build supports the own relay (`pandacode serve
   --device-json` and `--relay-token-file`), and stops with nothing changed if not.
2. It adds `services.pandacode-host.relay = "self";` to `/etc/pandaos/extra.nix`: it creates the
   file, or wraps the module already there, which it imports unchanged and keeps a copy of as
   `extra.nix.before-own-relay`. A file that already sets the relay itself is left alone, with a
   message saying what to change.
3. It runs `sudo nixos-rebuild switch --flake /etc/pandaos#pandaos`. If the rebuild fails before
   switching, it puts the earlier `extra.nix` back, so the server is as it was. On success it
   prints `panda-connect info`: what to enter in PandaCode.

To turn the relay off again, put `extra.nix.before-own-relay` back (or delete `extra.nix` if the
command created it) and rebuild.

**By hand (fallback).** On a PandaOS revision with relay support, when you would rather not use
the command, or on a box whose `local.nix` does not import `extra.nix`, save `services.pandacode-host.relay = "self";` in
`/etc/pandaos/extra.nix` as a NixOS module: create the file if it is missing (the installer writes
it only with `panda-install --extra-config`), with the minimal wrapper

```nix
{ ... }:
{
  services.pandacode-host.relay = "self";
}
```

or merge the line into the module that is already there. The installer's `/etc/pandaos/local.nix`
imports `extra.nix` when the file exists; `sudo grep extra.nix /etc/pandaos/local.nix` shows the
import, and on a box whose `local.nix` lacks it, add `./extra.nix` to its `imports`. Then run
`sudo nixos-rebuild switch --flake /etc/pandaos#pandaos`. That runs `panda-relay.service` (the
self-hosted relay) with the SSH tunnel socket `/run/panda-relay/tunnel.sock`;
`systemctl status panda-relay` should show it active. On the server, `panda-connect info` prints
the same module when the relay is off. Once PandaCode pins a PandaOS revision that ships it, the
wizard's **Server's own relay** switch runs `sudo panda-connect own-relay on` in its walkthrough
(see [The server's own relay in the wizard](#the-servers-own-relay-in-the-wizard)).
The dialog's "The server's relay isn't ready for SSH" error links here (**Learn how to turn on the
server's relay**), and its hint names the menu entry and the command: it is what a server whose
relay was never turned on answers, as well as one whose relay is not running.

### Connecting, step by step

**The happy path, over SSH as `panda`** (after the [one-time setup](#set-up-this-server)):

1. Settings → Connections → PandaOS → **Connect to PandaOS**; enter the server's host, keep the
   user `panda`, and choose **Switch and open browser**.
2. In the browser page that opens, check the device name and key fingerprint match the dialog,
   **type the confirmation** the dialog shows (such as `K7Q-4XM`), then choose **Approve**. The
   page has only **Approve** and **Deny** and grants nothing, since anything that can read the
   connect secret can start and confirm a request: Control on the server takes root.
3. Back in PandaCode, the Done step shows **Grant**: choose **Control** or **Full** (Full also
   starts new tasks there), then the button. PandaCode first reaches the server's own PandaCode host
   once over the relay, so the host records this computer (a host grants only a device it has seen),
   then runs root's `sudo panda-connect grant <device-id> control` (or `full`) on the server over
   SSH for you (sudo reads your password once; it is never saved). With **Full**, skip step 4. Or,
   instead of approving on the page in step 2, run `sudo panda-connect approve <request id> --grant
   control` on the server as root (the dialog and the page show it).
4. **Control** lets this computer follow and steer the server's existing tasks and answer their
   approvals; it **cannot start new tasks**. Starting new tasks needs **Full**: on the server, open
   the desktop menu **PandaCode Connect › Change device access**, pick this computer and choose
   **Full**, or run `sudo panda-connect grant <device-id> full` (the Done step shows the command
   with this computer's id and a **Copy** button).
5. Once it has Full, choose the server under **Run on** (the computer menu of a new task) to start
   a task there.

If you skip **Grant** (or it says the server hasn't seen this computer yet), this computer
is paired but has no access on the server. Choose the server under **Run on** once, so it lists
this computer as waiting for approval, then choose **Grant** again, or grant it on the
server: the desktop menu **PandaCode Connect › Change device access** (choose **Full** to start
tasks, **Control** to only follow and steer them), or `sudo panda-connect grant <device-id> full`.
See step 6.

The numbered steps below are the same path in detail, then HTTPS, edge cases and errors.

1. **Open the dialog.** Settings → Connections → PandaOS → **PandaOS relay** → **Connect to
   PandaOS**. The button is always enabled: it needs no saved setup and no PandaCode Connect
   (GitHub) settings in this build, only the address you type. Whether the server runs its own
   relay is checked when you connect: one that does not fails with "That address is not a
   PandaOS relay" or "The server's relay isn't ready for SSH" and says what to check.
2. **Choose how to reach the server.**
   - **SSH (recommended)** is selected: give the host, your SSH user (prefilled with `panda`,
     PandaOS's own account) and port, or pick a **Saved PandaOS server** to fill them in. No
     pairing code is needed over SSH.
   - **HTTPS address** takes the relay's address only, such as `https://relay.example.com` (a bare
     host means https; plain `http://` only for `127.0.0.1` or `[::1]`; no path, user name or
     password). It needs a code from the server (step 4b).
   - *Advanced → Relay socket on the server* is optional: leave it empty for the PandaOS default,
     `/run/panda-relay/tunnel.sock`. A custom path must be absolute, at most 104 characters, use
     only letters, digits, `.`, `_`, `-` and `/`, and have no empty, `.` or `..` parts.
3. **Confirm the switch.** One relay at a time: connecting signs this computer out of PandaCode
   Connect and removes it from that account's device list (or leaves the PandaOS relay it was on).
   Choose **Switch and open browser**. Over SSH to a server this computer has not seen before (or
   whose key changed), the dialog first asks you to check its SSH host key: see [Trusting the
   server's SSH host key](#trusting-the-servers-ssh-host-key).
4. **Approve in the browser.** PandaCode opens the server's approval page in your browser; the
   dialog's heading reads **Approve in your browser** (or **Open the approval page**, with the
   link, when the browser did not open). Either way, compare first: the dialog shows this
   computer's **Device** name and **Key fingerprint** (eight groups of four characters, such as
   `AB12 CD34 …`), and the page shows the requesting device's. Approve only if both match. The
   page's **Relay ID** (also in the dialog, "for information") only names the relay: anyone can
   read it, so it proves nothing. Then follow 4a or 4b.

#### 4a. Over SSH: approve with the confirmation

- The page asks for no pairing code. It asks for the **confirmation** the dialog shows (three
  characters, a dash, three more, such as `K7Q-4XM`): type it, then choose **Approve**.
- **Approve** signs this computer in without a grant. When the server's own host is enrolled at the
  relay, the page (and the dialog, with a **Copy** button) names the root command that approves and
  gives this computer Control on that host instead, `sudo panda-connect approve <request id> --grant
  control`. Starting new tasks there still needs **Full**, granted on the server (step 6).
- **Deny** needs the confirmation too, so only someone who sees the dialog can end the request.
  After a deny the dialog says the request was denied and not to retry: check that you are
  connecting to the right server.
- Why no code: PandaCode proves to the relay that it can read the relay's connect secret over SSH,
  without ever sending the secret. That is not proof that a person is at the page: anything that
  can read the secret over SSH as you (a script included) can start a request of its own, so
  approve only a request you just started and whose fingerprint matches.
- If PandaCode could not read the connect secret (an older PandaOS, say), the request needs a code
  as over HTTPS: the dialog says so and shows the command (4b).

#### 4b. Over HTTPS: approve with a code

- Every new device that connects over HTTPS must be approved on the server. On the server, run the
  command the dialog shows (its **Copy** button copies it), `sudo panda-connect approve <request id>` (the approval page prints
  the same command), or use the desktop menu
  **PandaCode Connect › Own relay: connect a device › Approve a request**, which picks the request and runs it. It shows the device and key fingerprint the code
  is for and prints a one-time code (valid 10 minutes) that approves only this request. The page
  prints the command with the grant it applies spelled out, `sudo panda-connect approve
  <request id> --grant control`: it also grants the device Control on the server's own host once
  the device reaches it (step 6), but only while the command keeps waiting in the server's terminal
  (about 15 minutes; Ctrl-C stops it). Control follows and steers existing tasks but cannot start
  new ones: run it with `--grant full` to let the device start tasks there, `--grant view` for
  read-only, or `--no-grant` (the menu's *No access yet*) for none. Otherwise grant it later as in
  step 6.
- Type the code on the page, then choose **Approve**. **Deny** needs a code for the request too;
  you can also deny on the server with `sudo panda-connect deny <request id>`.
- `sudo panda-connect pair` still prints an unbound code for compatibility: it approves whichever
  request it is typed into, and only on the HTTPS page, never over SSH. The code itself grants
  nothing (the page then names the grant step), but over HTTPS it can still end in **Control**: if
  `sudo panda-connect approve <request id>` is waiting for that same request, it grants the device
  Control once it opens the server, whichever code approved it. Anyone who reaches the HTTPS page
  with a live `pair` code can approve their own request, so treat the code like a password and
  prefer `approve`.

**Cancel** (or Escape) in the dialog stops the pairing; over HTTPS the page then says the request
was cancelled. Starting a new connect, or going back to PandaCode Connect, withdraws an HTTPS
request still waiting the same way. While you approve, a relay that is briefly out of reach (the
network drops, the tunnel restarts) does not end the wait: PandaCode keeps trying until the request
expires. On Windows the SSH tunnel uses a local TCP port that other programs on the computer can
reach; see [Remote access → Windows](remote-access.md#windows-the-tunnels-local-port).

5. **Done.** PandaCode finishes signing in by itself (a sign-in reply lost on the way back is
   retried and answered again with the same token). The Done step says what this computer may do on
   the server's own host (as the relay names it) and how to give it Full; it names the server under
   **Run on**, the computer menu of a new task, with a button that chooses it there, only for
   starting tasks once it has Full. **Show devices** opens Settings → Remote access with the PandaOS relay's
   device list. Signed out of a PandaOS relay later, Remote access offers **Connect to PandaOS
   again**; with no other computer paired, the Run on menu offers **Connect to PandaOS…** too.
6. **Grant it on each host.** Pairing signs this computer in to the relay; it does not let it do
   anything on a host yet. Each host (another computer, or the server's own `pandacode serve`)
   starts a device it has not seen before as **pending** ("Waiting for approval on …") until that
   host gives it View, Control or Full. **View** only reads tasks; **Control** also follows and
   steers existing tasks and answers their approvals; only **Full** starts new tasks (and merges
   or acts as a bot). A refused request says which level it needs and how to grant it.
   Root's `sudo panda-connect approve <request id> --grant control` grants Control for the server's own host, once,
   for a device it has not decided on yet; the Done step then says this computer can follow and
   steer the server's existing tasks, that starting tasks needs Full and how to give it (the desktop
   menu **Change device access** first, then `grant <device-id> full` with a **Copy** button), and
   only then names the server under Run on. The approval page says the same. After an approval on
   the page (which grants nothing), the Done step puts **Grant** (Control or Full) first, then Full,
   then Run on: Grant reaches the server's host once over the relay so it records this computer,
   then runs `grant <device-id> control` (or `full`) over SSH; after Full it names only Run on. The server can grant only a device it has seen
   with its key (`grant` refuses one it never saw, "This host has no device …", or one with no key
   on record, and the desktop menu does not offer it); if the host did not answer, Grant
   says the server hasn't seen this computer yet, and choosing the server under **Run on** once
   before trying again records it. After a code from
   `approve`, the Done step says the Control grant follows only if that command (with
   `--grant control`) was still waiting, that Full is needed to start tasks (or `approve <request id>
   --grant full` next time), and names Run on only for once it has Full. On a desktop host, grant it in that host's Settings → Remote access (or with a
   pairing code made there). On the PandaOS server's own host, open the server once from this
   computer (it then shows as pending), then on the server use the desktop menu **PandaCode
   Connect › Change device access**, or a shell (`pandacode` is not on `PATH` there; these wrap it
   for the host's user):
   - `sudo panda-connect devices` lists the relay's devices with their access on this host;
   - `sudo panda-connect grant <device-id> <view|control|full>` grants one;
   - `sudo panda-connect ungrant <device-id>` makes it pending again;
   - `sudo panda-connect approve <request-id>` (the same command as `approve-code`) prints the
     code bound to an HTTPS pairing request and then grants that device **Control** here once it
     has opened the server, if it is still waiting then (about 15 minutes); `--grant
     <view|control|full>` picks another level, `--no-grant` only approves.

   A grant takes effect on the device's next request, no restart. `ungrant` is not durable against
   the server's own tasks (they run as the agent user, which can write the host's grants back). The
   durable control is `sudo panda-connect revoke <device-id>`: it removes the device at the relay,
   its token stops working, and pairing the same computer again starts as pending (a blocked
   device stays blocked). How grants work under the wrapper: [Headless → Device
   grants](headless.md#granting-from-the-command-line).
7. **Sign the server's agents in.** Once this computer has Full access on the server (step 6:
   `sudo panda-connect grant <device-id> full`, or the desktop menu **PandaCode Connect › Change
   device access › Full**), Settings → Connections → Remote access → **Agent sign-in** lists Claude Code, Codex and GitHub (`gh`) on the server with their login state. **Sign in on**
   (next to the server's name) runs the sign-in on the server for the setup its agents use, and opens the sign-in
   page in this computer's browser: Codex shows a one-time code to enter there (its device-code
   sign-in; turn on device code sign-in in ChatGPT's security settings if it says it is off),
   Claude Code's page shows a code to paste back into the field, and GitHub shows gh's one-time code
   for `https://github.com/login/device`. GitHub signs in as the user PandaCode runs as (`agent`),
   the one that clones projects for remote tasks, so `sudo -u agent -i gh auth login` over SSH is no
   longer needed. No SSH or terminal on the server.
   See [Remote access → Agent sign-in](remote-access.md#agent-sign-in).

A computer the relay already lists can connect again only from the same PandaCode (it proves it
holds the same device key). Anything else gets "This computer is already registered on the
server"; revoke it there first with `sudo panda-connect revoke <id>`. Connecting again never
renames a device at the relay.

#### When connecting fails

| What happened | What to do |
|---|---|
| No `ssh` command on this computer | Install the OpenSSH client; on Windows, Settings → Optional features → OpenSSH Client. |
| SSH signed in, but your user may not use the relay | Sign in as the default user `panda` (it may use the relay). Or let this SSH user use it: add it to `services.panda-relay.connectUsers` in `/etc/pandaos/extra.nix` on the server and rebuild; if it still fails, check `systemctl status panda-relay` and `journalctl -u panda-relay`. |
| SSH signed in, but no relay answered ("The server's relay isn't ready for SSH") | The relay may never have been turned on: choose **Set up this server** (the error offers it), or on the server use the desktop menu **PandaCode Connect › Turn on own relay** or `sudo panda-connect own-relay on`; see [Turning on the server's own relay](#turning-on-the-servers-own-relay) (**Learn how** in the dialog opens it). If it is on, `systemctl status panda-relay` and `journalctl -u panda-relay` show whether it runs; check the socket under Advanced. |
| SSH could not sign in (`Permission denied (publickey)`) | Connecting signs in with an SSH key, never a password. Choose **Set up this server** (the error offers it) to add PandaCode's own key with your password once, or check the user and the server's authorized keys. **Learn how** in the dialog opens [Give this computer an SSH key](#add-an-ssh-key). |
| The server did not answer (refused, timed out, unknown host name) | Check the host and port, that the server is on, and your network. |
| **The relay didn't answer in time** | A slow network or relay, over HTTPS or SSH: check the address and your network, then try again. |
| The server's relay is full | Remove a device you no longer use on the server: `sudo panda-connect revoke <id>` (ids: `sudo panda-connect devices`), or the desktop menu **PandaCode Connect › Own relay: connect a device › Revoke device**. Then try again. Remote access can't do it: a PandaOS relay lets a device remove only itself. |
| The request expired or was declined | Over HTTPS, **Try again**, then approve the new request on the server (`sudo panda-connect approve <request id>`, or the desktop menu **PandaCode Connect › Own relay: connect a device › Approve a request**); over SSH, approve sooner. |
| **Too many wrong codes** | Nothing was approved. This ends only a request that needs a code (any HTTPS request, or an SSH one started without the connect secret), so **Try again** for a new request, then on the server run `sudo panda-connect approve <request id>` (or use its desktop menu **PandaCode Connect › Own relay: connect a device › Approve a request**) and type the code it prints on the approval page. Wrong confirmations (and wrong codes on a request started over SSH with the connect secret) lock only that browser session's page, never the request; reload the page and type it again. |
| **The pairing request was cancelled** | It was withdrawn before anyone approved it, so nothing was connected. **Try again** to start a new one. |
| **This computer is already registered on the server** | Run the `sudo panda-connect revoke <id>` the message names on the server, then try again. |
| An address that is not a PandaOS relay, or a refused pairing | Check the address. Over SSH, approve this computer on the server's page; over HTTPS, approve it on the server first (step 4b). |

**Edit address** goes back to the form. How the app tells these apart, and the tests that pin the
wording: [IPC → Connect to PandaOS](ipc.md#connect-to-pandaos-relay-switch).

### Trusting the server's SSH host key

PandaCode never accepts a server's SSH host key on its own. The first time you connect to a
server over SSH, or after its key changed, the dialog stops and shows the key's fingerprint for you
to compare with the server's console.

1. **New server.** **Check the server's SSH key** shows the key type and its SHA256 fingerprint.
   On the server's console, run `panda-connect info` and compare the SSH host key fingerprint it
   prints, or open its desktop menu **PandaCode Connect › SSH host key fingerprint** (on an older
   PandaOS without either, `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`). Only if
   every character matches, choose **Trust and connect**: PandaCode saves exactly that key to
   your known_hosts (normally `~/.ssh/known_hosts`) and connects. **Cancel** saves nothing. A key
   that is already trusted skips the question.
2. **Changed key.** **The server's SSH key has changed** is a warning: that is expected after a
   reinstall, but it can also mean someone is intercepting the connection. It shows the key the
   server sends now and where the old one is saved (`file:line`).
   - Check the new fingerprint on the server's console with `panda-connect info`.
   - Only if it matches, choose **Replace saved key…**. A second screen asks you to type (or paste)
     at least the last 8 characters of the fingerprint `panda-connect info` prints on the server
     (case matters; spaces and a leading `SHA256:` are ignored) and says what will change.
     **Replace and connect** goes ahead only if they are the end of the key the server sends now:
     it removes the old entry for this server (the previous file is kept as `known_hosts.old`),
     saves the new key and connects. If they don't match, nothing is written; type them again or
     go **Back**, which changes nothing.
   - PandaCode does not edit an old key saved in a system-wide file (such as
     `/etc/ssh/ssh_known_hosts`) or in an entry that also covers other servers (a wildcard such as
     `*.example.com`). The dialog then says why and shows the manual steps: remove the old entry
     with the `ssh-keygen -R` command it shows (or ask the computer's administrator), then
     **Check again**. A key marked as revoked is never trusted.
3. **Servers behind a jump host.** If your SSH config reaches the server through `ProxyJump` or
   `ProxyCommand`, PandaCode can't fetch its key through the proxy, so it doesn't offer to trust
   one: the dialog says so. Connect once with `ssh` in a terminal (it shows the fingerprint to
   compare with `panda-connect info`), then **Check again**.

If `ssh` still refuses the key after it was trusted (for example a `UserKnownHostsFile` PandaCode
cannot read), the dialog stops with an error instead of asking again. How the key is fetched and
compared: [IPC → SSH host keys](ipc.md#ssh-host-keys).

Settings → Connections → Remote access shows the relay in use (**Relay: PandaOS**, its name, how it
is reached and its address). **Switch back to PandaCode Connect** asks first, then removes this
computer from the PandaOS relay and returns it to PandaCode Connect, signed out. Its device list
has no **Revoke** on other devices (a PandaOS relay lets a device remove only itself): a note
there, and each device's info mark, name the server's ways instead, `sudo panda-connect revoke
<device-id>` or the desktop menu **PandaCode Connect › Own relay: connect a device › Revoke
device**. The native
commands are in [IPC → Connect to PandaOS](ipc.md#connect-to-pandaos-relay-switch) and
[Remote access → Tauri commands](remote-access.md#tauri-commands-ui-contract).

### The server's own relay in the wizard

**Configure → Access & connectors** has a fourth switch, **Server's own relay**. It is gated on
one constant, `OWN_RELAY_MIN_PANDAOS` in `src/pandaos-core.ts`: the first PandaOS revision that
ships `components/pandacode-host/relay.nix` with a server PandaCode package whose `pandacode serve`
supports `--device-json` and `--relay-token-file`.

- **Today it is off.** No PandaOS revision the wizard pins (`v0.2.0`, or the T3 Code build
  after it) has `relay.nix`, so the constant is `null`. The switch is shown disabled with "Needs a
  newer PandaOS release than v0.2.0; PandaCode Connect works today." The wizard never stores it as
  on and never emits `relay = "self"`, because that line fails `nixos-rebuild` on those revisions.
  On a server that already runs a newer PandaOS, turn the relay on from its desktop menu or with
  `sudo panda-connect own-relay on` as in [Turning on the server's own
  relay](#turning-on-the-servers-own-relay), then connect as above.
- **Once the pin reaches it** (the constant names that commit and `PANDAOS_PIN_HISTORY` lists
  it), the switch turns on with no other change. It is exclusive with PandaCode Connect: turning
  one on turns the other off. The walkthrough's Connect section then replaces the GitHub sign-in
  steps with **Turn on the server's own relay** (`own-relay`: runs `sudo panda-connect own-relay
  on`, PandaOS's own switch, as in [Turning on the server's own
  relay](#turning-on-the-servers-own-relay): it checks the build, edits `extra.nix`, rebuilds and
  restores `extra.nix.before-own-relay` on failure), **Check the relay is running**
  (`own-relay-verify`: `panda-relay.service` active and the tunnel socket present) and **Connect
  this computer to the server's relay** (`own-relay-connect`: the SSH dialog above, with host,
  user and port filled in). The saved setup stores it as `ownRelay` (`pandaos.rs` `own_relay`,
  default off), and it counts as a way to reach the box.

`tests/pandaos-own-relay.test.mjs` covers both paths (gated and enabled);
`tests/pandaos-wizard.spec.ts` checks the gated switch in the app.

## Setup modes

| Mode | Title | Default profile | Default SSH user |
| --- | --- | --- | --- |
| `connect` | Connect an existing PandaOS box | `headless` | `panda` |
| `install-remote` | Install on a remote server with an agent (SSH + kexec, or a virtual ISO console) | `server` | `root` |
| `install-usb` | Install on a local PC or mini-PC (USB) | `headless` | `panda` |
| `boat-server` | Connect a PandaOS boat microVM server | `server` | — (no SSH) |

Installed PandaOS refuses root SSH logins, so only `install-remote` starts as `root` (on the
provider OS); switching the setup type swaps the SSH user only while it holds the previous default.
A custom `sshPort` applies only to the provider OS of a remote install (`preflight`,
`record-network`, `kexec`) and to the Direct T3 tunnel of `connect` and `install-usb` (`-p <port>`).
Generated SSH commands always use explicit `-p <port>`, including the remote preflight and Direct
T3 tunnels, even when the port is 22. The live ISO, the kexec installer and a freshly remote-installed box listen on port 22; with a
custom port set, those steps say so.

Profiles: `headless` (Headless agent box, `~113 MB RAM`; "add T3 Code via update", since `v0.2.0`
does not preinstall it), `desktop` (Desktop + Computer Use, `~176 MB RAM`; both figures match the
PandaOS README) and `server` (Self-hosted boat server, needs KVM). Box setups pick PandaCode Connect
(on by default), T3 Code Connect or Direct T3 Code (an SSH tunnel to port 3773), plus agent CLIs
(`claude-code`, `codex`, `gemini-cli`, `opencode`). The two T3 options are mutually exclusive (the
wizard and the native store refuse both). **Server's own relay** is a fourth switch, disabled
until the pinned PandaOS ships it (see [The server's own relay in the
wizard](#the-servers-own-relay-in-the-wizard)); it and PandaCode Connect turn each other off.
A server install also asks for a domain, an optional
**TLS email (optional)** (ACME) and the trust model (trusted single owner or multi-tenant). A blank
email is valid on every profile: `panda-install` runs without `--acme-email` (Caddy registers
without a contact) and the prompt says "ACME email: none (optional; omit --acme-email)"; a non-empty
value must pass the strict email rule.

## Wizard

Use **Choose setup** to select a mode, then fill in **Configure**. Walkthrough and Launch agent
unlock once Configure is valid. **Continue** remains keyboard-focusable while it saves. Editing
Configure mid-save keeps you there. A failed autosave shows an error banner with **Retry save**
beside the Walkthrough heading. See [validation
parity](pandaos-validation.md#validation-parity) and [probes](pandaos-validation.md#probes).

Configure and Launch show dismissible errors in flow below the footer. Long errors wrap and
scroll by keyboard, with 0 px of footer shift and 0 px of overlap. If you move focus while
**Retry** or a removal is pending, completion preserves your new focus.

Box setups need an access method, except a server-profile install (none needed) and an existing
server-profile box (an agent CLI is enough). Remote kexec and existing boxes with Direct T3 Code
need an SSH host and user. With a remote virtual ISO, `sshHost` is optional and `sshUser` can be
blank when no host is set. With USB and
Direct T3 Code, **Host or IP (optional)** has a linked first-boot hint. Enter the box's IP when
known, including after first boot, and supply the SSH user. If you select **Test SSH reachability**
with a blank host, the wizard shows a field error and scrolls the focused host field into view.
It sends no SSH probe.

For an existing `boat` server, enter the HTTPS URL and API key, then choose the secondary
**Connect boat server** button. PandaCode keeps one `boat` connection. The form and the live
checklist use the same normalized API base. They ignore trailing slashes and preserve the path.
For example,
`https://api.example.com/team-a/api/v1` and `https://api.example.com/team-b/api/v1` are different
endpoints. An existing-server setup uses its **API URL** field as the expected endpoint. A server
install expects `https://api.<domain>/api/v1`. If you connect a different URL in the install's
inline form, it shows **Connected to a different endpoint** and the checklist does not detect
the connection for that setup. Editing the URL updates the connection state in place and keeps
focus in the URL field.
Returning to the PandaOS tab refreshes boat status, including changes made elsewhere in Settings.
Boat labels include non-default endpoint paths in the saved setup, launch summary and
connection messages. Replace shows both paths when the hosts match, including the default
path, and wraps the full question. Disconnect asks “Disconnect boat for all tasks?”
After a successful Connect or Disconnect, keyboard focus returns to **Disconnect** or **API key**,
respectively, if you are still on the same step and have kept focus in the form.

PandaCode and its browser preview validate the HTTPS API base and reject non-string
`options.apiUrl` values other than null. Native `cloud_connect` verifies the key with two
authenticated requests, each requiring direct HTTP 200. `GET <apiBase>/me` must return a
nonblank `user.login` and read-only `GET <apiBase>/sandboxes?limit=1` must return a
`sandboxes` array, which checks `vms:read` access. Use the `/api/v1` compatibility base.
PandaOS native `/v1/me` omits `user.login` and its API lacks `/sandboxes`.

The authoritative v1 `boat_key` record stores the key, canonical API URL, sanitized account
detail and verified identity derived from `user.id` (when present) and `user.login`. That ID
distinguishes server instances that issue different account IDs at the same URL. Boat cloud
tasks and bridges require both the recorded URL and account identity to match the current
connection. When the authenticated native `/v1/me` returns 404 or 405 and no team ID is
available, the binding combines verified user identity with a domain-separated SHA-256 key
fingerprint. Older user-only bindings cannot authorize tasks after a key switch. Account switches, rebuilt instances with changed identity and legacy unbound tasks
fail closed before the task can send its checkout or credentials.

A cross-process lock serializes connection changes. PandaCode migrates legacy connection
metadata before stripping `apiUrl` and `detail` from `settings.json`, preserving the connection
and `inheritEnvironment`. A legacy raw key requires an explicit, readable, valid HTTPS endpoint.
If the endpoint is missing or unavailable, reconnect in Settings. Boat migration and other
cloud settings writers share the atomic `cloud::update_settings` transaction. On macOS,
disconnect removes the legacy Keychain entry before changing `secrets.json`. Keychain failures
other than `errSecItemNotFound` leave the connection in place. PandaCode screens authenticated
errors and account detail for reflected credentials. Boat command output from stdout and stderr
is replaced with `[redacted]` if it reflects the API key.
The separate SSH and Boat probes reject excluded IP destinations before connecting. The native
Boat probe and authenticated requests connect directly to validated IPs with proxies and
redirects disabled. See the [native contract](ipc.md#pandaos).

The walkthrough groups installs into **Prepare**, **Install PandaOS**, **Configure server** (server
profile) and **Connect**, as applicable. Existing boxes and `boat` servers use a single
**Connect** list. **Copy** copies the command and **Wrap** toggles line wrapping. Ticking a step
updates the checklist on the saved setup without saving your other draft edits. Checklist writes
run in order per setup, and save errors stay scoped to that setup. Every save and
every tick keeps only step IDs the current setup has on some host OS, so switching the setup type
or profile clears stale ticks. Each step has one primary action. The hero button becomes
secondary after Choose and the sticky **Continue** stays secondary.

## Walkthroughs

Downloads stay on HTTPS with TLS 1.2 or later, including redirects. Every generated `curl` command
puts `-q` first to ignore `.curlrc`, so a local `location` setting cannot make `/healthz` follow
redirects. See the [download and health-check details](pandaos-validation.md#walkthrough-downloads-and-health-checks).

**Connect** (and the end of every box install):

- PandaCode Connect: sign in here, then `sudo panda-connect sign-in --device-name <name>` in a
  private terminal and `panda-connect status --json` on the box. On `install-usb` the sign-in step
  notes that a fresh `v0.2.0` USB install asks on `tty8` at first boot "Connect this
  box to PandaCode now? [y/N]" (the later multi-choice picker is not in that release); if you
  answered `y`, run `panda-connect status --json`. Skip explicit sign-in only if it reports
  `"signedIn":true`, `"service":"active"` and the intended `deviceName`. Otherwise run
  `sudo panda-connect sign-in --device-name <name>` with the intended name.
  For a new install or a fleet with duplicate device names, explicitly confirm the matching
  Linux device in the walkthrough before PandaCode auto-ticks the box-side Connect steps.
  Matching only considers non-current Linux devices with `host: true`. The chooser wraps the
  full `device.id` and the `fingerprint` when available. The walkthrough, chooser and setup prompt
  share this stock-tool command. Run it on the box and compare the full ID. Substitute your app
  ID in the path if you use a different build.

  ```sh
  sudo awk -F'"' '$2 == "deviceId" { print $4; exit }' /var/lib/agent/.local/share/ai.pandacode.desktop/remote.json
  ```
  PandaCode saves its `remoteDeviceId` and matches that ID on later checks. When keyboard focus
  stays in the box-confirmation step as the chooser closes, the replacement control is focused
  and scrolled into view. An existing-box setup without a binding can match a unique name.
  When Direct T3 is the only access path, the hero shows **SSH, then direct T3** for a remote
  install, or **Direct T3** otherwise.
- T3 Code Connect: `sudo t3-connect sign-in`, then `sudo t3-connect devices` and `sudo t3-connect
  approve <CODE>`; Direct T3 Code instead: `sudo t3-connect start` and `sudo t3-connect pair`.
  Either way **Check T3 Code is running** (`t3-verify`) follows: `t3-connect status --json`, looking
  for `"signedIn":true` and `"service":"active"` (Direct: `"service":"active"`), else `sudo
  journalctl -u t3code-sign-in -o cat -b` or `t3-connect logs -b`, read in your own private terminal
  (sign-in logs can show device codes). Direct T3 Code then adds the `t3-tunnel` from this computer,
  `ssh -N -p <port> -L 3773:127.0.0.1:3773 -- <user>@<host>` (configured user and port in
  `connect` and `install-usb`, `panda` and 22 by default; always `panda@<host>` on 22 after a remote
  install, since installed PandaOS disables root SSH). `connect`, USB and virtual-ISO setups run
  `update-for-t3` first.
- Agent CLIs: `sudo panda-agents-install …` without T3, or the `agents.nix` fallback on any T3 setup
  (see [Agent CLIs on T3 boxes](#agent-clis-on-t3-boxes)); then provider sign-ins in a private
  session (`sudo -iu agent <cli>`), then `sudo panda-agents sync --user agent && sudo panda-agents
  doctor --user agent`.

**`server` profile** (USB or remote install):

1. DNS records before the install (a **DNS provider** step): `api.`, `ssh.` (DNS-only, TCP 2222),
   `desktop.`, `*.desktop.` and `*.vm.` under the domain. Multi-tenant servers put the VM and
   desktop domains on a registrable domain separate from the API's.
2. `panda-install --profile <profile> [--build] --user panda --hostname <slug>` (a slug of the
   device name, else `pandaos`; every install mode passes both) with `--domain`, `--acme-email`
   (only when entered) and `--untrusted-tenants true|false`; multi-tenant adds `--build`,
   `--vm-domain`, `--desktop-domain`, `--dns-provider` and `--extra-config` (with the Caddy DNS
   plugin's SRI hash from a dry build and `services.boat.gateway.environmentFile` pointing to
   `/var/lib/secrets/caddy-dns.env`).
3. **Rebuild on first boot (mandatory)** (`first-boot-rebuild`): every trusted install from the
   prebuilt USB ISO (no `--build`) runs `sudo nixos-rebuild switch --flake /etc/pandaos#pandaos`,
   then `cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params || sudo reboot`
   (reboots only when the kernel parameters changed); until it succeeds the system keeps the
   placeholder domain. With T3 on, the combined `update-for-t3` step runs here instead.
   Installs completed with `--build` skip this first-boot rebuild. For an offline virtual ISO
   server install without `--build`, follow the first-boot steps below.
4. On multi-tenant installs, run **Set DNS provider credentials on first boot**
   (`dns-credentials`) in a private terminal on the installed server after first boot or any
   required reboot. The command creates `/var/lib/secrets` with mode `0700` and the
   `/var/lib/secrets/caddy-dns.env` file with mode `0600`. In `sudoedit`, enter the DNS provider's
   environment variable and value, then save so Caddy restarts before `server-verify`. Keep the
   credential out of chat and shell history.

   ```sh
   sudo install -d -m 0700 /etc/pandaos /var/lib/secrets &&
     sudo sh -eu -c 'umask 077; touch /var/lib/secrets/caddy-dns.env; chmod 600 /var/lib/secrets/caddy-dns.env' &&
     sudoedit /var/lib/secrets/caddy-dns.env &&
     sudo systemctl restart caddy
   ```
5. Pass **Verify the running server before guest import** (`server-verify`) on every kexec,
   virtual ISO and USB server install. It queries `systemctl show` and requires
   `ActiveState=active` and `NeedDaemonReload=no` for `boatd`, `boat-api`, `boat-gateway` and
   `caddy`. It looks up the running `boat-gateway` service's `MainPID`, reads its live arguments
   from `/proc/$pid/cmdline` and requires a single `-domain` value that exactly matches the
   configured domain. A stale `boat.localhost` argument, pending daemon reload or PID change
   fails the check. It also runs
   `cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params`.
   Rebuild if the domain differs, or reboot if the kernel parameters differ, then rerun the checks.
6. From this computer, check public HTTPS `/healthz` immediately after `server-verify` and before
   importing guests. Both shells bypass proxies, refuse redirects and print `OK` only on HTTP 200.
7. Choose one default `ubuntu-24.04` guest image. Use slim for headless VMs or full for
   browser-desktop VMs. Importing full into `ubuntu-24.04` replaces slim. To keep both, import
   slim as the default and insert `--id ubuntu-24.04-full` before the file arguments in the full
   import command. Set `services.boat.localImages = [ "ubuntu-24.04" "ubuntu-24.04-full" ];` in
   `/etc/pandaos/extra.nix` and rebuild to expose both images. Keep slim first so
   `ubuntu-24.04` remains the default. Both downloads stage on
   disk in `/var/tmp/pandaos-guest.XXXXXX` and clean up on exit. PandaOS mounts `/tmp` as tmpfs
   (`boot.tmp.useTmpfs = true`), so the ~5 GB peak full-image download fits on an 8 GiB server
   with sufficient free disk space. Verify checksums and GitHub attestations before importing.
   The full image ships in two parts and the assembled file is checked too. If you signed in
   with `gh` on the server, run `gh auth logout` after importing.
8. Run **Create the first boat owner key** (`owner-key`) in a private terminal on the box. It runs
   only `sudo boat-admin init >/dev/null`. Read `/root/boat-owner-token` privately and save the key
   in your password manager before running **Delete the one-time owner token file**
   (`boat-token-cleanup`), which runs `sudo rm -f /root/boat-owner-token`.
9. On this computer, install the checksum- and attestation-verified `boat` CLI. If needed, add
   `~/.local/bin` (macOS/Linux) or `%LOCALAPPDATA%\boat\bin` (Windows) to PATH. Run the guarded
   sign-in below in a private terminal, then run the separate **Check the boat CLI sign-in**
   step.
10. In **Connect boat in PandaCode**, enter the API URL and key and select **Connect boat server**.
    It uses the same `cloud_connect` command and inline Disconnect confirmation as Configure.

The `boat-server` mode runs only the client steps in one five-step **Connect** list: `healthz`,
`boat-cli`, `boat-login`, `boat-whoami` and `boat-connect`; its **This computer** switch covers all
but the last.

### Private boat CLI sign-in

The `boat-cli` step installs and attests the pinned `boat` binary. The sign-in and account
check derive the login base by stripping a terminal `/api/v1` or `/v1`, preserving any
reverse-proxy prefix. For example, `https://api.example.com/team-a/api/v1` uses
`https://api.example.com/team-a/v1/me`.

Pipe the key from your password manager into `boat-login` in your private terminal.
Both `boat-login` and `boat-whoami` check `GET <loginBase>/v1/me` directly over HTTPS with
TLS 1.2 or later and zero redirects. For `/healthz` and `/v1/me`, both shells validate every DNS
answer and connect to a checked IP without a proxy. POSIX uses `curl --resolve` with
`--noproxy '*'` and `--max-redirs 0`, and passes the bearer header via stdin with `curl -K -`.
PowerShell uses `TcpClient` to connect to a checked IP and `SslStream` with TLS 1.2 and
certificate validation against the HTTPS hostname. It sends one HTTP request and refuses
redirects. Failed checks report status without printing reflected response bodies.

Before atomically saving the key and URL as JSON in the per-endpoint `BOAT_CONFIG` file,
`boat-login` requires HTTP 200 and a JSON account object with nonempty string `user.id` and
`team.id` fields. It uses mode `0600` at
`~/.config/boat/servers/<slug>.json` on POSIX and a user-only ACL at
`%USERPROFILE%\.config\boat\servers\<slug>.json` on Windows. `boat-whoami` checks the saved
`"url"` against the expected login base before sending the key.

Before each follow-up CLI command, rerun `boat-whoami` for the same direct HTTPS endpoint and
proceed only after HTTP 200. Use the generated example with that endpoint's `BOAT_CONFIG`.
It clears `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, their lowercase forms, and
`BOAT_API_KEY`, `BOAT_API_URL` and `BOAT_URL`. The built-in checks and PandaCode's Boat
connection pin validated IPs and refuse redirects. The upstream Boat CLI follows 3xx redirects,
including after a successful precheck. Use the CLI only with a trusted, direct HTTPS endpoint.
Keep `--api-url` from overriding the verified endpoint.

**`install-remote` over SSH + kexec**:

1. Preflight over SSH: x86_64, UEFI, a Secure Boot byte of 0 (and KVM for a server), `free -h` (at
   least 8 GiB RAM, 16 GiB or more for server or desktop), `lsblk`, and a non-empty root
   `authorized_keys` whose fingerprints it prints (`ssh-keygen -lf /root/.ssh/authorized_keys`) so
   you confirm it lists your own key, not a provider stub, before kexec. The Secure Boot read and
   the `authorized_keys` test use `sudo` unless the SSH user is `root` (`sshUser === 'root'`), since
   minimal rescue images often lack `sudo`.
2. DNS records (server profile), then record the network (`ip -brief addr`, `ip route`, `ip -brief
   link` for the uplink MAC, and `/etc/resolv.conf`).
3. Boot the checksum-pinned `nixos-images` kexec installer. A download or checksum failure
   stops the subshell without closing your SSH session. An exit trap removes the temporary
   directory. If upstream rebuilds the rolling `nixos-25.05` asset, its checksum must still match.
4. **Write extra.nix on this computer** (`extra-template`): the minimal network config from PandaOS
   `docs/install.md` ("Hosted server over ssh (kexec)"), matching the uplink by MAC with a static
   address, gateway routes and DNS. An IPv4 SSH host fills the `/32` address; every other value is a
   documentation placeholder to replace with what you recorded. A wrong value makes the box
   unreachable until the provider's rescue system.
5. After reconnecting on explicit port 22 (`ssh -p 22`, `scp -P 22`), upload `/root/extra.nix`
   (`upload-extra`). The POSIX block uses `&&` and the Windows PowerShell 5.1 block checks
   `$LASTEXITCODE` so only a successful upload reaches the remote nonempty-file and UEFI checks. An IPv6 host is bracketed and the scp destination
   single-quoted (`scp -P 22 -- extra.nix 'root@[2001:db8::1]:/root/extra.nix'`), so the colons are not
   read as the path separator and zsh does not glob the brackets; `ssh` gets the bare address.
6. Free disks held by software RAID (`/proc/mdstat`; `mdadm --stop` and `--zero-superblock` only
   after you confirm the exact paths).
7. Remove any stale `pi` link and build from the flake pinned to the [setup's commit](#pinned-pandaos-revision).
   The command chains `rm -f pi && nix build … && ./pi/bin/panda-install …`, so a failed build
   cannot launch an old installer. The install passes `--profile <profile> --build --user panda
   --hostname <slug> --sudo-nopasswd --ssh-key '<your-public-key>' --extra-config /root/extra.nix`
   and pauses for disk confirmation.
8. **Check the network and boot entry, then reboot**: `mount -o subvol=@
   /dev/nvme0n1p2 /mnt` (with a comment to also mount `@nix` on `/mnt/nix`), `efibootmgr -c -d
   /dev/nvme0n1 -p 1 -L PandaOS -l '\EFI\systemd\systemd-bootx64.efi'` and `efibootmgr -o 0001,0002`
   to keep the provider's PXE entry first (disk and entry numbers are examples). After the reboot,
   verify the new SSH host key before replacing the `known_hosts` entry.

**`install-remote` with `iso`** starts at the provider console. For servers, prepare DNS. Download,
verify and attest the ISO, then boot it from the provider console. Leave **Host or IP (optional)**
blank to start from the console. The launch summary shows **Provider console (live ISO)**, and
the launch button reads **Launch ISO install agent**. Enter the live ISO's IP after boot, or enter an
existing SSH host to test reachability to the provider OS before booting. In the live ISO, add
your SSH key for the live user and SSH in as `panda@<address>` (port 22 whatever `sshPort` says;
the `iso-boot` block ends with the commented `# ssh -p 22 -- panda@<address>`, `--` included).
Check whether the provider supplies DHCP. For static IP, run `nmcli device status` at the
provider's web or IPMI console to find the uplink, then configure the live ISO with `nmcli`
using the provider's address, prefix, gateway and DNS before connecting over SSH. Write the
persistent settings to `extra.nix` on the live ISO, matching the uplink by MAC as shown in the
pinned PandaOS `docs/install.md`. Include any tenant settings in the same file and pass
`--extra-config /path/to/extra.nix` to `sudo panda-install --build`.

The agent runs `sudo panda-install --profile <profile> --build --user panda --hostname <slug> …
--sudo-nopasswd --ssh-key '<your-public-key>'`: remote installs always build so the box gets your
key (and domain) on first boot, since SSH is key-only and root cannot log in afterwards. Where the
VM cannot fetch keys or build during boot (an offline private console), install without `--build`
yourself at the console with `sudo panda-install --ssh-key '<your-public-key>' …`. Enter
passwords privately at the console. At **Unmount the virtual ISO and reboot into PandaOS**
(`iso-reboot`), unmount the ISO in the provider panel and reboot. Verify the new SSH host key
over a trusted channel before reconnecting as `panda` on port 22.

For an offline server install without `--build`, sign in at the provider console on first boot.
For static IP, find the uplink with `nmcli device status` and add and activate a temporary manual
IPv4 connection with `nmcli` using the provider's address, prefix, gateway and DNS. Write the
persistent settings to `/etc/pandaos/extra.nix`. Once networking works, every server installed
without `--build` needs `sudo nixos-rebuild switch --flake /etc/pandaos#pandaos`. On a remote virtual ISO server with T3 enabled, complete
offline network recovery, then run the combined T3 pin and rebuild before server verification and guest import. Agree on the reboot
before running `cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params || sudo reboot`
after a successful rebuild. Check `ip addr` and `ip route`, inspect
`sudo nix eval /etc/pandaos#nixosConfigurations.pandaos.config.services.boat.untrustedTenants`,
run `server-verify` to confirm each service is active and check the domain and kernel parameters,
and review `sudo journalctl -b -u panda-boot-check.service` before preparing or importing guest
images and bringing up Boat. Keep the provider console open until post-reboot SSH works.
The walkthrough and setup-agent prompt include this handoff.

**Remote `desktop` installs** (kexec or virtual ISO): `--sudo-nopasswd` without `--password-hash`
leaves the local password unset, which the desktop greeter needs at the console, so the install
step says to set one over SSH (`sudo passwd panda`) or set
`pandaos.desktop.autologinUser` in `extra.nix` before signing in at the console.

**`install-usb`**. Download the ISO, attest it with `gh`, then flash the USB stick.
Windows, macOS and Linux stage the ISO and checksums in a fresh directory on the destination
filesystem for each run. Concurrent downloads stay isolated. The directory is cleaned up on exit,
and the final ISO is replaced only after SHA-256 matches. Virtual ISO uses the same download.
Continue after `VERIFIED <iso>` appears. On macOS and Linux, the flash block records the selected
whole USB disk's identity before staging or attesting the ISO. Linux requires a removable USB
disk's `/dev/disk/by-id/usb-…` path. macOS requires a whole external disk with `Protocol: USB`.
The caller attests a read-only copy in a private `0700` staging directory. Under `sudo`, the
script makes a second read-only copy in a root-owned `0700` directory, re-verifies its SHA-256
against the recorded digest and opens it on FD 3.

The script rechecks the disk identity, unmounts its volumes (including synthesized APFS
descendants on macOS) and requires zero mounts. It opens the disk on FD 4 and rechecks the
identity again. Linux checks the opened block device's major and minor numbers. macOS uses
the raw character device. Both write with `dd <&3 >&4`, using the already opened ISO and disk.
A failed check stops the write. On Windows, use Rufus in DD image mode or balenaEtcher.
Check firmware, boot the USB and confirm the target disk before installing. Direct T3 Code needs your
SSH public key at install time. At **Remove the USB stick and reboot into PandaOS** (`iso-reboot`),
unplug the USB stick, reboot, and sign in at the console or over SSH as `panda` if you installed an
SSH key. Run first-boot commands after that handoff. A fresh install uses `panda@<host>:22`.
The Direct T3 tunnel uses the configured user and an explicit `-p <port>` for a box that already has those settings.
For a custom destination on a fresh box, connect on the default first or provision the custom
user or port with `--build --extra-config` before switching to it.

## Setup agent

Choose an installed harness and an approval mode it supports. **Ask first** is the default.
OS installs lock the chat to **Ask first**. Both **Auto** and **Full access** are disabled.
Only harnesses in `PROMPTING_STANDARD_HARNESSES` can **Launch agent** or **Review in chat**
for an OS install. **Copy prompt** remains available.

**Preview exact agent instructions** shows pinned runbooks, your choices, completed steps and
safety gates. See [harness classifications and confirmation controls](pandaos-validation.md#harness-and-approval-behavior).

**Mode-scoped safety gates**: the prompt numbers only the gates the setup can hit,
under "Hard safety gates (never skip, even if I seem to say so or the fetched document differs):".

| Mode | Gates, in order |
| --- | --- |
| `install-remote`, `server` (12) | Disk confirmation, hardware/KVM, secrets, human-only steps, SSH host key, kexec or virtual ISO network lockout, install provenance, running server verification, `/var/tmp` guest staging, hardened `/healthz`, guarded `boat login`, endpoint-bound `boat-whoami` |
| `install-remote`, `headless` or `desktop` (7) | Disk confirmation, hardware, secrets, human-only steps, SSH host key, kexec or virtual ISO network lockout, install provenance |
| `install-usb`, `server` (12 with PandaCode Connect, 11 without) | Disk confirmation, hardware/KVM, secrets, human-only steps, SSH host key, install provenance, USB attestation followed by unmount and zero-mount checks, optional `tty8` first-boot handoff, running server verification, `/var/tmp` guest staging, hardened `/healthz`, guarded `boat login`, endpoint-bound `boat-whoami` |
| `install-usb`, `headless` or `desktop` (8 with PandaCode Connect, 7 without) | Disk confirmation, hardware, secrets, human-only steps, SSH host key, install provenance, USB attestation followed by unmount and zero-mount checks, optional `tty8` first-boot handoff |
| `connect` (5) | Read-only checks first, secrets, human-only steps, SSH host key, flake-only provenance |
| `boat-server` (6) | Read-only checks first, boat secrets, boat provenance, hardened `/healthz`, guarded `boat login`, endpoint-bound `boat-whoami` |

- **Disk**: before any erase, format, flash, partition or RAID-metadata clear, list the disks on the
  writing machine (Linux `lsblk -o PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,MOUNTPOINT`, macOS `diskutil
  list`, Windows the Rufus or balenaEtcher picker) and stop until you confirm the exact device in
  your own words, again after every reboot or device change; never pass `--yes` to `panda-install`
  or pipe confirmations into it (`yes | …`, `echo y | …`). **Hardware**: x86_64, UEFI, Secure Boot
  byte 0 (and `/dev/kvm` for a server).
- **Secrets**: never print, log, capture or commit secrets, and never read or edit
  `/etc/pandaos/local.nix` (use `agents.nix` and `extra.nix`); the boat variant covers the API key,
  owner token, passwords and provider tokens, and the key only reaches `boat login --key-stdin` from
  your private terminal and PandaCode's key field.
- **Human-only steps** (firmware, device approvals, pairing links, DNS, passwords, sign-ins; the
  `connect` wording drops firmware and DNS) go to you. **SSH host key**: before a new host (never
  `StrictHostKeyChecking=no` or an unapproved `accept-new`) or replacing a `known_hosts` entry, show
  the fingerprint and wait for your OK. The **kexec network gate** confirms root's
  `authorized_keys` and records the network before kexec, writes `/root/extra.nix` after
  reconnecting to the RAM installer, and checks the built network config and `efibootmgr` entry
  before rebooting. The **virtual ISO network gate** checks DHCP, directs the agent to the pinned
  static-network example for live `nmcli` and persistent `extra.nix` setup, and keeps the
  provider console available until post-reboot SSH succeeds. After leaving the provider OS, SSH
  and SCP to the live ISO, kexec installer or installed PandaOS use explicit `ssh -p 22` and
  `scp -P 22` so a port from the old OS’s SSH configuration cannot carry over.
- **Read-only first**: `connect` starts with `panda-connect status --json`, `t3-connect status
  --json` and `panda-agents doctor`, asks before any rebuild or `/etc/pandaos` change and never
  reinstalls, repartitions or erases. For `boat-server`, start with read-only service checks.
  The three HTTP and sign-in gates apply to `boat-server` and both server install paths. Check
  `/healthz` for a direct HTTP 200, run guarded login privately, then check the account with
  the matching per-endpoint `BOAT_CONFIG`. The local CLI install has its own provenance gate.
- **Provenance**: installs never flash an ISO, import guest images or use a `boat` binary unless
  checksum and `gh attestation verify` passed (`boat` in its temp folder, never via `install.sh`)
  with the three [pinned flags](pandaos-validation.md#supply-chain-pins) spelled out. The prompt
  stages guest images in a disk-backed directory under `/var/tmp` and cleans up on exit.
  PandaOS mounts `/tmp` in RAM. Delete the download and stop if verification fails.
  `boat-server` applies verification to the `boat` binary (`boat_SHA256SUMS`); `connect` installs only from
  the box's pinned flake (`agents.nix` plus `nixos-rebuild`, or `panda-agents-install`), never a
  curl-piped installer or unverified binary.
- **Boat HTTP checks**. The prompt embeds the same hardened `/healthz` command as the walkthrough
  and requires `OK` on direct HTTP 200 before proceeding. Remote origins require HTTPS with
  TLS 1.2+. It also includes the exact guarded CLI sign-in command for you to run privately.
  For the follow-up B4 smoke test, rerun `boat-whoami` before each `boat new`, `boat exec` and
  `boat delete`. Use the generated proxy and Boat environment cleanup and the verified
  per-endpoint `BOAT_CONFIG` each time. See [Private boat CLI sign-in](#private-boat-cli-sign-in).
  A prompt built without an OS selection includes both POSIX and PowerShell commands.

Remote installs add: "`panda-install` prompts interactively without `--yes`, so run it over a TTY
(`ssh -t -p 22`) and pause at its disk confirmation gate until I confirm the exact device." After the
install (kexec or virtual ISO) the prompt sends every later SSH step to `panda@<host>:22` (root SSH
is disabled). A non-22 `sshPort` is named as the provider OS port only. For USB with Direct T3
Code, the prompt gives the configured tunnel destination and the fresh-install SSH handoff above.

**Review in chat** saves the setup and opens a new task with the prompt in the composer, unsent.
**Launch ISO install agent** (virtual ISO with no SSH host), **Launch agent on server** (other
remote installs) or **Launch setup agent** (other modes) saves and sends the prompt as it stood
when you confirmed.

For `install-remote` and `install-usb`, both launch paths create the chat through
`pandaos_create_install_chat({ provider, model, title?, host, operation })`. It creates the Ask
first chat and its `pandaos_install_locked` marker in one SQLite transaction on `sessions`.
The lock survives a missing legacy sidecar. `update_session` refuses other approval modes,
and `configure_session` refuses providers outside the 12 allowed prompting harnesses. Run
admission and the harness console check both restrictions. Architect refuses Agent Teams
and background worker dispatch for locked chats. See [PandaOS IPC](ipc.md#pandaos).

**Launch confirmation.** On other setup modes, PandaCode asks before
auto-sending on **Auto**, on **Full access** where available, and on **Ask first** with an
unprompted harness. This includes `boat-server`,
whose walkthrough installs the local `boat` CLI. Choose **Cancel**, **Review in chat** or
**Start anyway**. Changing the setup, harness or approval mode closes the confirmation.

## Pinned PandaOS revision

Runbooks, raw files and flakes are pinned to immutable 40-character commit SHAs, never to a branch:
no link PandaCode emits points at a mutable `main`. `src/pandaos-walkthrough.ts` picks the commit:

| When | Commit |
| --- | --- |
| T3 Code is off (default) | `3756311ed30253e1b6a461bbedcc6e580317610a`, the pinned tag `v0.2.0` |
| T3 Code Connect or Direct T3 Code is on (box modes) | `50bf8e0fdf8743b1e1c099e40506b86b0c71ba2f`, a pinned post-`v0.2.0` commit that includes `t3-connect` |

Runbooks and flakes follow the selected commit. ISOs, guest images, the `boat` CLI and
their checksums come from the pinned `v0.2.0` release. USB and virtual ISO installs switch
to the T3 commit on first boot when T3 is enabled. Kexec builds from that commit directly.

**Update for T3 Code** (`update-for-t3`) runs on the box before the `t3-connect` steps for
`connect`, `install-usb` and `install-remote` with the virtual ISO console (`installMethod` `iso`),
which may still run `v0.2.0`. The step needs a network and is safe to rerun.

If `command -v t3-connect` already succeeds, the command skips pinning. Otherwise a portable
POSIX `awk` guard requires exactly one active, single-line `inputs.pandaos.url` assignment in
`/etc/pandaos/flake.nix`. Nix `/* ... */` block comments and `#` line comments cannot satisfy
the guard. It rejects duplicates, including assignments split across lines or using quoted
attribute names, and rejects quoted PandaOS attribute assignments, `inputs.pandaos = { … };` attrsets and
nested `inputs = { pandaos.url = …; };` assignments in both pin and rollback. `FLAKE_AWK` also rejects dynamic attribute paths such as
`inputs.${"pandaos"}.url`.
It also rejects unsupported refs such as `release-lts`. Pinning accepts only `github:AICodeKing/pandaos/` followed by
`release`, `v0.2.0` or the full T3 commit SHA. The successful rewrite is installed by atomic
rename before `sudo nix flake update pandaos --flake /etc/pandaos`,
`sudo nixos-rebuild switch --flake /etc/pandaos#pandaos` and `command -v t3-connect`.
On a prebuilt trusted server install, the combined T3 step also performs the mandatory
first-boot rebuild and checks whether changed kernel parameters require a reboot.

**Auto-updates on T3 boxes** differ by how the box reached the T3 commit:

- **pinned boxes** (`connect`, USB and virtual-ISO installs) stay on `50bf8e0`: auto-updates
  report no new release and do not resume on their own. Once a release includes `50bf8e0`, return to
  `github:AICodeKing/pandaos/release` with the command in the walkthrough or prompt. It uses the same
  comment-aware guard, accepting only the T3 commit or `release`, then runs `sudo panda-update run`.

- **kexec T3 installs** are built from the T3 commit but `/etc/pandaos/flake.nix` still tracks
  `github:AICodeKing/pandaos/release`, so `panda-update-verify` refuses
  `panda-agents-install` and `panda-update` on its **descent check** (`origin/release` does not
  descend from the running `50bf8e0`) until `origin/release` includes `50bf8e0`. A note says so on
  every kexec T3 install, even with no agent CLIs selected: in the remote-install detail
  (multi-tenant included), in `agent-clis` when CLIs are chosen, and in the
  prompt, which adds "Do NOT run `sudo panda-agents-install` or `panda-update` on this box."

### Agent CLIs on T3 boxes

The locked-version fallback (`agent-clis`) applies on every T3 flow (any mode but
`boat-server` with a T3 option on). PandaCode skips `sudo panda-agents-install`; the step
(`AGENT_SETUP.md`'s locked-version fallback) writes `/etc/pandaos/agents.nix` and rebuilds from the
box's locked flake, so it works on pinned and kexec T3 boxes alike. It is one `&&` chain (one
line in the prompt), so the rebuild and sync skip if `tee` fails (shown for `claude-code` and
`codex`). Without T3 the step stays `sudo panda-agents-install <clis>` (on `install-usb` its detail
adds that the first-boot picker on `tty8` can do this too).

```sh
printf '%s\n' '{ ... }: { pandaos.agents.clis = [ "claude-code" "codex" ]; }' |
  sudo tee /etc/pandaos/agents.nix >/dev/null &&
  sudo nixos-rebuild switch --flake /etc/pandaos#pandaos &&
  sudo panda-agents sync --user agent && sudo panda-agents doctor --user agent
```

> **Warning:** `/etc/pandaos/agents.nix` *replaces* the declarative CLI list; it does not merge.
> Keep every CLI you want installed selected (especially on an existing box), or the rebuild
> removes the unselected ones. The step says so, and the prompt tells the agent to confirm the
> full CLI list with you before writing the file.

## Reference

Saved setups, boat connection updates and `secret_store::update` share a bounded exclusive
locking implementation. When the filesystem lacks advisory locking, PandaCode uses a dot-lock
that atomically publishes the process ID, timestamp, ownership token and hostname, plus the
process start identity when available. A start mismatch detects local PID reuse. Foreign or
unverifiable owners are never reclaimed based on age. A sibling `.reclaim` lock serializes
orphan recovery. `DotLock` cleanup checks the file identity and the original ownership token
before unlinking. See the [recovery rules](pandaos-validation.md#locking).

Storage, [locking](pandaos-validation.md#locking), [validation
parity](pandaos-validation.md#validation-parity), [IPC commands](pandaos-validation.md#ipc-commands),
[probes](pandaos-validation.md#probes), [tests](pandaos-validation.md#running-the-tests) and
[CI](pandaos-validation.md#ci) are in [PandaOS storage, validation and tests](pandaos-validation.md);
the native contract is in [IPC → PandaOS](ipc.md#pandaos).
