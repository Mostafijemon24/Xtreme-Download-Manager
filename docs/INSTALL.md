# Installing XDM (Extreme Download Manager)

Get installers from the [GitHub Releases](https://github.com/Mostafijemon24/Xtreme-Download-Manager/releases/latest) page.


## macOS (Apple Silicon and Intel, macOS 11+)
1. Open `XDM_1.0.0_universal.dmg` and drag **XDM** into **Applications**.
2. The first time, right-click XDM → **Open** → **Open**. This build isn't notarized by Apple yet, so a normal double-click from a downloaded copy is blocked by Gatekeeper. You can also use System Settings → Privacy & Security → **Open Anyway**.
3. For video conversion, install FFmpeg (`brew install ffmpeg`) or choose its location in Settings → Video & audio. Plain downloads work without it.
4. Browser: add the XDM extension to your browser (Settings → Browser Integration → **Add extension**). Nothing else is needed: XDM registers with every browser when it is opened, and the extension connects by itself.

No licence key, account or trial is needed: everything is available.

## Windows 10/11
Run `XDM_1.0.0_x64-setup.exe`. The installer registers XDM with every browser, so the extension connects by itself once it is added. This installer is unsigned (SmartScreen will ask) and has not been run on Windows yet. Uninstall from Settings → Apps.

## Linux
`sudo apt install ./XDM_1.0.0_amd64.deb` (Debian/Ubuntu 22.04+) or `sudo dnf install ./XDM-1.0.0-1.x86_64.rpm` (Fedora). The package registers XDM with Chrome, Chromium, Edge and Firefox for every user; other browsers are registered when XDM is first opened. FFmpeg comes from your distribution. There is no AppImage yet.

## Troubleshooting
| Problem | What to do |
|---|---|
| "XDM quit unexpectedly" | Send `~/Library/Logs/XDM/xdm.log`. Version 1.0.0 already recovers from the old shared-database problem (see the test report). |
| "XDM can't be opened because Apple cannot check it" | Right-click → Open (see step 2). |
| A notice says the download list couldn't be read | The old file was kept next to the new one as `xdm.sqlite.unreadable-<time>` in `~/Library/Application Support/XDM`. |
| Video conversion buttons are greyed out | Install FFmpeg, or set its path in Settings → Video & audio. |
| The extension says "Waiting for XDM" | Open XDM once; it connects by itself within a few seconds. On macOS, XDM must be in the Applications folder (not run from the disk image). |
