# MCP

6529 AI speaks the Model Context Protocol (MCP) both ways. Apps on this
computer that speak it, such as Claude Desktop and Claude Code, use 6529
AI's tools. They read web pages, search the web, work in a folder you
share, run code in a VM or gVisor session, and ask the models 6529 AI
serves. Chat, in turn, gives its models the tools of the MCP servers you
add.

Each direction starts off, and you turn it on in **Settings** while the
page is signed in ([getting-started.md](getting-started.md), step 1).

## Let other apps use 6529 AI's tools

1. Turn on the tools you want to offer under **Tools in Chat** in
   **Settings** ([tools.md](tools.md)). An app gets only the tools that
   are on there.
2. In **Settings**, under **MCP server**, turn on **Offer tools to other
   apps**. The choice is kept in `mcp.json` in the data folder.
3. In **Keys**, make a key for the app with **MCP** ticked, and copy it:
   the page shows it once. On the command line:

   ```bash
   6529-ai-cli keys create claude-desktop --mcp
   ```

   A key lasts 30 days unless you give `--days`, at most 90. Revoke it
   in **Keys** to cut the app off at once.
4. Connect the app, as below. **Connect Claude Desktop or Claude Code**
   under **MCP server** shows the same config with this computer's own
   address in it.

Every app reaches the MCP server with a key of its own, which you can
see, limit to models and revoke in **Keys**. The owner token and the
page's sign-in don't open it.

### Claude Desktop

Claude Desktop starts the servers it uses as commands, so it runs
`6529-ai-cli mcp`, which passes its messages to 6529 AI with your key.
Put this in `claude_desktop_config.json`, in `%APPDATA%\Claude\` on
Windows and `~/Library/Application Support/Claude/` on macOS, with your
key in place of `6529ai_your_app_key`, then quit Claude Desktop and
start it again.

On Windows:

```json
{
  "mcpServers": {
    "6529-ai": {
      "command": "C:\\Program Files\\6529 AI\\bin\\6529-ai-cli.exe",
      "args": ["mcp"],
      "env": { "AI_6529_MCP_KEY": "6529ai_your_app_key" }
    }
  }
}
```

On macOS, `command` is
`/Applications/6529 AI.app/Contents/Resources/6529-ai/bin/6529-ai-cli`.
On Linux the data folder is the service's account's alone, so
`6529-ai-cli` can't read the service's address there: give it with
`"args": ["mcp", "--url", "http://127.0.0.1:PORT/mcp"]`, where `PORT` is
the port in the page's address.

`6529-ai-cli mcp` reads the key from `AI_6529_MCP_KEY`, or from a file
with `--key-file FILE`, never from its arguments. Before it sends the
key it checks that the program on the port is your 6529 AI, as every
other command does; with `--url` it can't, so give `--url` only on
Linux. The key sits in `claude_desktop_config.json` as plain text, so
any program that can read that file can use it.

### Claude Code

Claude Code reaches 6529 AI over HTTP itself:

```bash
claude mcp add --transport http 6529-ai http://127.0.0.1:PORT/mcp --header "Authorization: Bearer 6529ai_your_app_key"
```

### Other apps

Any MCP client that speaks streamable HTTP can use the address
`http://127.0.0.1:PORT/mcp` with the header `Authorization: Bearer
<key>`. It authenticates with app keys only, so an app that wants an
OAuth sign-in, or runs in a web page, can't connect. The server speaks
MCP 2026-07-28 and the 2025 versions that open with `initialize`:
2025-11-25, 2025-06-18 and 2025-03-26. Each message is one POST, and the
server keeps no session between them.

### What each tool does for an app

| Tool | Asks you first | What it reaches |
| --- | --- | --- |
| `read_page` | No | A web page, through the tools' proxy, which refuses addresses that aren't public and records each request |
| `web_search` | No | Brave Search or Tavily, with your search key; each search counts against it |
| `list_files`, `read_file` | No | The folders you share with MCP apps, and nothing outside them |
| `write_file`, `delete_file` | Yes, showing the change | The same folders |
| `run_code` | Yes, showing the code | A session of the key's own on this computer, which reaches only the hosts listed under **Run code** |
| `ask_model` | No | The chat models the key lists, or every chat model for a key that lists none. Off until you turn on **Let apps ask models** |

An app's page reads and searches run without asking, since the app
already has what it read and reaches the internet itself. In Chat they
ask first while a chat has a folder, because an address can carry the
folder's words out.

To share a folder, pick it for a chat first ([tools.md](tools.md), "Work
in a folder"), then tick it under **Folders apps can use**.

### Answering an app's call

When an app calls `write_file`, `delete_file` or `run_code`, a box
shows at the top of every screen of the page. It names the key, and
shows what the call would do: the change to the file, the file to
delete, or the code. Press **Allow it**, **Refuse**, or **Allow its
writes from now on** (its deletes, its runs) to let that key's calls of
that tool run without asking. **Keys with MCP**, under **MCP
server**, lists what each key does without asking, and takes it back.

You answer in the page, so a call waits while the page is closed. It
waits up to 5 minutes when the app takes a stream, as Claude Code and
Claude Desktop do, and 50 seconds when it doesn't. Then the app hears
that you haven't answered yet. The call keeps waiting in the page for
10 minutes, and once you allow it, the same call runs when the app sends
it again. A call you refuse is refused again at once for 10 minutes, so
an app that keeps sending it asks you once. Allowing that key's calls of
the tool from now on clears the refusal.

## Use your own MCP servers in Chat

1. In **Settings**, under **MCP servers in Chat**, open **Add a
   server**.
2. Give it a name. Its tools reach the model as `mcp_<name>_<tool>`.
3. Choose where it is:
   - **An address**: its streamable HTTP address, `https://` for a
     server elsewhere, or `http://` for one on this computer, and a
     token if it needs one. The token is sent as `Authorization: Bearer`
     to that address only.
   - **A command on this computer**: the program, its arguments one a
     line, and any environment variables it needs, one `NAME=value` a
     line.
4. Press **Add the server**. 6529 AI connects, lists the server's tools,
   and keeps the server only if that works.

Under **Its tools** each tool has a switch, and **Ask me before each
call**, on for every tool until you turn it off. In Chat, the line under
the message box counts the tools of your servers, and each call shows as
the tool's name and its server's. Before a call that asks, the card
shows the arguments the model wrote, with **Run the tool** and
**Refuse**.

A server that needs an OAuth sign-in can't be added: give it a token,
or run it as a command.

### Where a server's traffic goes

- A server at an address on this computer is reached directly.
- A server elsewhere is reached through the tools' proxy over HTTPS. The
  proxy refuses addresses that aren't public, and **Requests the tools
  made** under **Tools in Chat** lists each request.
- No request follows a redirect, so a token goes only to the address you
  gave.
- A command runs as 6529 AI's account: your own on Windows and macOS,
  `ai6529` on Linux. It gets its arguments, the variables you gave, and
  the few a program needs to start, such as `PATH`. On Linux it runs
  under the service's unit, which hides `/home` and lets it write only
  in the data folder and `/var/lib/6529-ai-folders`, so a command that
  needs more fails there.

Tokens and variables are kept in `keys/mcp-server-<id>.json` in the data
folder, readable by 6529 AI's account alone, and the page never shows
them again. Removing a server deletes the file. When a server repeats
its token or a variable's value back, in an error, its output or a
tool's description, 6529 AI shows and logs `[redacted]` in its place.
That covers values of 8 characters or more; a shorter one would match
ordinary words.

## What a page or a server can still do

Everything a tool brings back reaches the model between two markers,
under a line that names its source and says it is data. That holds for
a page, a file, a command's output, a model's answer and a server's
result. A model can still follow words inside them. These questions are what stop such
words from reaching your files or running code:

- An app's `write_file`, `delete_file` and `run_code` ask you, unless you
  let that key skip the question. An app that runs every call its model
  asks for can be talked into any call that doesn't ask: reading a page
  with your folder's words in its address, or a search.
- A server's tools ask you before each call, unless you turned that off
  for a tool. A server's descriptions of its tools reach the model too,
  and can hold words written to steer it. Read them under **Its tools**.
- A server decides what its tool does. Its hints, such as "read only",
  are shown and never decide whether Chat asks: only you do. Your yes
  covers the arguments you see, not what the server does with them.
- A command you add can do anything 6529 AI's account can, reading the
  data folder included. Add one only as you would run it yourself.

## How it was tested

This build ran on Windows Server 2025 on 29 November 2026, from a data
folder of its own, with Qwen3-4B (`Q4_K_M`) on the CPU through
llama.cpp `b12110`. The service's log held no key and no token
afterwards.

- [deploy/mcp/e2e.mjs](../../deploy/mcp/e2e.mjs) drove `/mcp` with the
  official MCP TypeScript SDKs and a key made with MCP allowed:
  `@modelcontextprotocol/sdk` 1.32.2, which spoke 2025-11-25, and
  `@modelcontextprotocol/client` 2.4.0, which agreed on 2026-07-28
  through `server/discover`. Each connected over HTTP, and through
  `6529-ai-cli mcp` started as a command, as Claude Desktop starts a
  server. Each listed the tools and read `https://example.com/`, its
  text quoted between the markers. Each listed the shared folder without
  a question, wrote a file once the person allowed it, and saw a refused
  delete stay undone. A made-up key got HTTP 401.
- Claude Code 2.1.296, with an MCP config of its own and no other, used
  6529 AI over HTTP: it read `https://example.com/` and answered
  "Example Domain", and wrote a file once allowed. Through `6529-ai-cli
  mcp`, its `ask_model` call got 51 from Qwen3-4B for 17 times 3, and it
  listed the shared folder.
- In the page, an SDK client's `write_file` showed at the top of the
  screen with its change, and **Allow it** let it run. In Chat,
  Qwen3-4B called the `get-sum` tool of the MCP project's reference
  server, `@modelcontextprotocol/server-everything` 2.4.0, run as a
  command. The card asked first, with the server and the arguments.
  After **Run the tool** the model answered "The sum of 19 and 23 is
  42." The same server, added at its HTTP address with **Add a server**,
  listed its 23 tools. The cards were also checked 375 pixels wide.
- Chat's client reached that reference server as a command and at its
  HTTP address, both over 2026-07-28. Text came back quoted, an image was
  named and left out, and a structured result came back as JSON text. A
  tool that asked the client for sampling failed with the server's
  reason, and a tool the server didn't list was refused.

Claude Desktop is the one client on this list that hasn't run against
6529 AI. Its config above follows its documentation for a server it
starts as a command, and `6529-ai-cli mcp` ran that way under both SDKs.
`run_code` over MCP ran against the tests' stand-in sandbox, since
Windows Server runs no sessions, and `web_search` against the tests'
stand-in search API.
