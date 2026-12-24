# 6529 AI 0.1.0-rc.13

Earlier releases of 6529 AI had their own updater. Starting with
`0.1.0-rc.13`, 6529 AI uses the shared
[6529 Updater](https://github.com/6529-Collections/6529-updater)
library to check packages.

## Installing the update

If you run `0.1.0-rc.11`, update now. Support ends on 27 December 2026
at 04:06:33 UTC. Your copy keeps running, but the updater cannot
restore that version. If the update fails, install the latest test
release from [6529.io/ai](https://6529.io/ai).

Your current copy of 6529 AI installs this update. The Windows and
macOS installers and the Debian packages support automatic updates.
With that setting on, 6529 AI downloads the package and installs it
when 6529 AI has no work running. To turn off automatic updates, open
**Settings**, go to **About** and turn off **Install updates automatically**.

If you installed a Linux archive (`.tar.gz`), update by hand. For a
Debian package, keep the build you have now, CPU or CUDA. The
[download page](https://6529.io/ai) lists the packages for each system.

## What changes for future updates

- 6529 AI selects the package for your operating system and processor.
  For Debian it also checks the package name, version and architecture.
  It checks the file on disk against the size and SHA-256 in the
  release list. The list still requires both publisher signatures.
- Before restarting 6529 AI, the updater checks a second time for
  running work. It waits for a streamed reply to finish, for a model
  to finish downloading or starting, and for an active virtual machine
  or hosting session to end.
- If a later update fails, 6529 AI checks that the previous release is
  still allowed and that it can verify its copy before going back.
  If recovery fails, reinstall by hand. Keep your data folder,
  including your models and settings.
- The Update screen shows support deadlines in UTC.

## Chat

The border around the message box is now 1.5 pixels wide, up from 1.
Notes about tools and images sit above the box, outside the typing area.
