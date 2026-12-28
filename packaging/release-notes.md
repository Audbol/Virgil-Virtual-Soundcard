**Virgil** (**V**irtual **I**nterface **R**outing **G**ateway for **I**nteroperable **L**ow-latency audio) is a free, open-source virtual soundcard for Dante® networks. It appears as a device that Dante-compatible routing software can route, and your audio apps see an ordinary soundcard (ASIO, Core Audio, ALSA). Network compatibility comes from virgil-dante, Virgil's own Dante-compatible library, written from public sources only. See [CHANGELOG.md](https://github.com/Audbol/Virgil-Virtual-Soundcard/blob/HEAD/CHANGELOG.md) for what changed.

## New in 0.9.1

- **Virgil starts by itself when the network is late.** If its first start failed, for example because Windows was still bringing up the network adapter, 0.9.0 stayed off the Dante network until it was restarted by hand. Virgil now keeps trying.
- **Dante Controller shows the real link speed**, which 0.9.0 always reported as unknown.
- **Open report:** one Raspberry Pi user lost some hundred milliseconds of audio every few seconds with 0.9.0. The cause is not known. If you see this, please send a report (Settings › Dropouts and diagnostics… › Save report…).

## New in 0.9.0

- **A new Dante engine.** Virgil now speaks Dante through its own library, virgil-dante (in `dante/`, MIT or Apache-2.0), instead of Inferno.
- **Lower latency:** about 3 ms less round trip at default settings than 0.8.7 on our test PC.
- **Clearer route errors**, for example "access control denied" when Dante Via's access control does not allow Virgil.
- **Updating from 0.8.x:** if Virgil's receive channels show no routes after the update, route them again once in Dante Controller.

## Downloads

| You have | Download | Then |
|---|---|---|
| **Windows 10/11** | `Virgil-*-win64-setup.exe` | Run it. **Virgil Control** opens and stays in the notification area; pick your network interface in Settings. Choose *Virgil* as the ASIO device in your DAW. |
| Windows, no install | `Virgil-*-windows-x64-portable.zip` | Unzip. Run `register-asio-driver.cmd` as administrator, then double-click `virgil-control.exe`. |
| **macOS 11+** (Apple silicon or Intel) | `Virgil-*-macos.pkg` | Open it and follow the installer. Pick *Virgil Virtual Soundcard* in Audio MIDI Setup or your app. |
| macOS, no install | `Virgil-*-macos-portable.zip` | Unzip, run `install-driver.command`, then open **Virgil Control**. |
| **Debian 12+ / Ubuntu 22.04+** | `virgil_*_amd64.deb` | `sudo apt install ./virgil_*_amd64.deb`, then open **Virgil Control** from the applications menu (it also sits in the tray). Apps use the ALSA device `virgil`. |
| **Fedora / RHEL / openSUSE** | `virgil-*.x86_64.rpm` | `sudo dnf install ./virgil-*.x86_64.rpm` (or `zypper install`). |
| Linux, no install | `Virgil-*-linux-x86_64.tar.gz` | Unpack, run `./setup-alsa.sh`, then `./virgil-control`. See `START-HERE.txt`. |
| **Raspberry Pi** (64-bit Raspberry Pi OS 12+) | `Virgil-*-raspberry-pi-installer.sh` | Download it on the Pi, open **Terminal** (don't double-click the file; that opens it in a text editor) and run `bash ~/Downloads/Virgil-*-raspberry-pi-installer.sh`. It installs Virgil, names the device `Virgil-<hostname>`, picks the wired network port, sets the CPU for low latency and starts the service, then tells you how to open the control panel. Use wired Ethernet. |
| Raspberry Pi, package only | `virgil_*_arm64.deb` | `sudo apt install ./virgil_*_arm64.deb` (no automatic setup). |
| Raspberry Pi / arm64, no install | `Virgil-*-linux-arm64.tar.gz` | As for the Linux tarball. |

Windows and the Raspberry Pi are in daily use, and macOS users run it too. The newest features are less proven: audio interface inputs and outputs (ASIO on Windows, Core Audio on macOS), desktop audio on macOS and Linux, the 0.5 ms mixing tick, the app windows that replace the browser pages, and the Wi-Fi settings (latencies up to 200 ms, the Wi-Fi clock filter; see *Dante over Wi-Fi* in the README) pass their automated tests but have seen little real-world use yet, so reports are welcome (Settings › Dropouts and diagnostics… › Save report…).

**Updating:** install the new version on every computer that runs Virgil; its drivers and service must be the same version.

Then, in your routing software, subscribe Virgil's receive channels to your transmitters (and other devices to Virgil's transmit channels).

**Independent project, no warranty.** Virgil is not affiliated with, authorized, endorsed or certified by Audinate. It contains no Audinate software, firmware or documentation. The installers are unsigned, so Windows SmartScreen and macOS Gatekeeper will ask you to confirm the first time you run them. Licensed under the GPLv3; see `NOTICE.md` for trademarks and third-party licences.

Dante® is a registered trademark of Audinate Pty Ltd. ASIO is a trademark and software of Steinberg Media Technologies GmbH.
