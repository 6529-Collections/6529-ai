# 6529 AI 0.1.0-rc.15

6529 AI now keeps your saved files if it cannot read the full list of LoRA adapters, MCP servers or models from other companies. Earlier versions sometimes treated a failed read as an empty list.

## Saved settings

If 6529 AI pauses changes to a list, the error message names the file to check. For LoRA adapters, check `loras.json`. For MCP servers, check `mcp-servers.json`. For other companies, check `upstreams.json`. Back up the files and keys before you repair them, then restart the 6529 AI service. This update cannot recover files an earlier version already removed.

If a switch between web search providers fails to save, the previous provider and search key stay in place. If a network change fails, the app keeps provider edits you saved during the switch.

## Running sessions

6529 AI can convert replies from Anthropic to the OpenAI format. If your app disconnects during a reply, 6529 AI now closes the connection to Anthropic even when the reply has paused.

On Linux, you can offer more computing capacity without disturbing the files that running sessions use. The sandbox helper now removes only session folders it created.

## Install the update

If you installed 6529 AI on Windows, on macOS or from a Linux package (`.deb`), the app can update itself. With automatic updates on, it downloads the update and installs it when idle. To turn them off, open **Settings**, go to **About** and turn off **Install updates automatically**.

If you installed a Linux archive (`.tar.gz`), update by hand. For a Debian package, keep the build you have now, CPU or CUDA.

The updater cannot roll back to `0.1.0-rc.11`. If an update fails, install the latest test release from the [download page](https://6529.io/ai).
