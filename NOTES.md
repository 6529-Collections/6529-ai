# 6529 AI 0.1.0-rc.13

This is the first test release of 6529 AI to use [6529 Updater](https://github.com/6529-Collections/6529-updater).

## Installing the update

Your current copy of 6529 AI handles the update to this release. Where
automatic updates are available and turned on, it downloads the update
and installs it when idle. To turn them off, open **Settings**, go to
**About** and turn off **Install updates automatically**.

If you installed a Linux archive (`.tar.gz`), update by hand. If you
installed a Debian package, keep the same CPU or CUDA version. The
[download page](https://6529.io/ai) lists the packages for each system.

## What changes for future updates

- 6529 AI checks that the package matches your installation. It checks
  the file size and SHA-256 against the release list on disk before it
  installs. The list still requires both publisher signatures.
- The updater checks again for work before it restarts 6529 AI. It
  waits for a streamed reply to finish, a model to download or start,
  and an active virtual machine or hosting session to end.
- If an update fails, 6529 AI checks that the previous release is
  still allowed and that it can verify its copy before going back.
  If recovery fails, reinstall by hand. Keep your data folder,
  including your models and settings.
- The Update screen shows support deadlines in UTC.

## Chat

The message box has a clearer border. Notes about tools and images sit
above the box, leaving the typing area separate.
