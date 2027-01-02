# 6529 AI 0.1.0-rc.15

6529 AI now keeps your saved files if it cannot read the full list of LoRA adapters, MCP servers or models from other companies. Earlier versions sometimes treated a failed read as an empty list.

## Saved settings

If the app pauses changes to a list, check the error message and repair the affected file before restarting 6529 AI. This update cannot recover files an earlier version already removed.

If a switch between web search providers fails to save, the previous provider and search key stay in place. If a network change fails, the app keeps provider edits you saved during the switch.

## Running sessions

When a client disconnects during a translated Anthropic reply, 6529 AI closes the connection to the provider even if the reply has paused.

On Linux, starting another offer keeps the image a running session uses. The sandbox helper checks that it created a session folder before removing it.

## Install the update

If you installed 6529 AI on Windows, on macOS or from a Linux package (`.deb`), the app can update itself. With automatic updates on, it downloads the update and installs it when idle. To turn them off, open **Settings**, go to **About** and turn off **Install updates automatically**.

If you installed a Linux archive (`.tar.gz`), update by hand. For a Debian package, keep the build you have now, CPU or CUDA.

The updater cannot restore `0.1.0-rc.11`. If an update fails, install the latest test release from the [download page](https://6529.io/ai).
