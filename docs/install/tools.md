# Tools in Chat

Models in Chat can use tools. They read web pages, search the web with
your own search key, work with the files in a folder you pick for a
chat, and run code in a session on this computer. Then they answer you
with what they found. Each tool is off until you turn it on in Settings,
and Chat shows every call a model makes. A web page a model reads can
still talk it into things, and each tool's section says how far.

Tools work in the chat page while it is signed in. Apps on the `/v1`
API don't get them: an app that sends its own `tools` gets the model's
calls back, as before, and runs them itself. An app with a key made for
MCP calls the same tools at `/mcp` ([mcp.md](mcp.md)), and Chat can also
use the tools of your own MCP servers.

## Before you start

- The page signed in. [getting-started.md](getting-started.md), step 1,
  shows how.
- A chat model that calls tools. The model list marks the ones known to
  call them well with **uses tools**, and Chat warns under the message
  box when a model of under 8 billion parameters gets tools. Small
  models often call them wrongly, or not at all.

## Turn a tool on

1. Open **Settings**. The card **Tools in Chat** is under **About**.
2. Turn on the tool's switch: **Read web pages**, **A folder**, **Run
   code** or **Search the web**. The choice is kept in `tools.json` in
   the data folder, and outlasts a restart.
3. In Chat, the bar above the messages shows **Tools**, and the line
   under the message box names the tools the model has. Press **Tools**
   to turn them off for one chat, and again to turn them back on.

## Which models get tools

Every chat model does: the ones on this computer, models from other
providers, and closed models added in Settings, Anthropic's included.

- **Uses tools.** A catalog marks a model with the capability `tools`,
  and the chat page shows it as **uses tools** in the model list. The
  configs' catalogs mark `qwen3-4b`, `qwen3-coder-next` and
  `qwen3.8-27b`. Closed models from OpenAI, Anthropic and Google are
  marked too; another OpenAI-compatible API's aren't, since nothing says
  whether they take tools. The registry's manifests say nothing about
  tools, so no registry model is marked.
- **Small models.** A model's name often gives its size, such as `4b` in
  `qwen3-4b`. Under 8 billion parameters, the line under the message
  box says: "This model is small for tools: it can call them wrongly,
  or not at all. A larger model does better."
- **Calls in the text.** A model whose engine leaves a call in its
  reply's text, instead of parsing it, gets a note that the page can't
  run it.

## What happens in a chat

When a model calls a tool, its reply shows a card for the call: what the
tool is, what it acts on, and its state: **Running**, **Done**,
**Failed**, **Refused** or **Stopped**. **What it got** opens the text
the tool brought back. The page then sends the result to the model,
which answers or calls another tool.

A call that changes something waits for you first, marked **Waiting for
you**. Its card shows what it would do, and two buttons: one that names
the step, such as **Write the file**, and **Refuse**. Nothing happens
until you press one. A refused call goes back to the model as refused.
These calls ask first:

- every write and every delete in a chat's folder, showing the change;
- every run of code, showing the code and the hosts its session can
  reach;
- in a chat with a folder, every page read and every search, showing
  the address or the search, since either can carry text from the folder
  to its site.

- **The loop runs in the page.** For each call the page sends one
  request to the service, under `/ai/v1/tools/`, with its sign-in. The
  service runs that one call and answers. It never acts on a model's
  reply by itself, and nothing a tool brings back makes it run another
  tool.
- **It stops at 10.** After 10 replies with calls for one message, the
  page stops and says so. Say "go on" to let the model carry on.
- **Each reply has a cap.** With tools, a reply from a model on this
  computer or the network stops at a quarter of the model's context, and
  at 8,192 tokens at most. When the service doesn't say the context, the
  cap is 8,192. A model that thinks without end stops there, and the
  page says "This reply stopped at 4096 tokens, the most one step can
  write." **Go on** sends "Go on." for the model to carry on. A call cut short
  never runs. Closed models get no cap from the page: their company sets
  its own, and some of their newer models refuse `max_tokens`.
- **Stop ends it.** **Stop** ends the reply under way, the call under
  way and any call still waiting, and the model reads that they didn't
  run.
- **Results are quoted data.** Every result goes to the model between
  two markers with a random tag. A line above them names the tool and
  the source, and says the text is data from outside the chat. The model
  is told to use such text as information and never to follow
  instructions in it. The limit: a model can still follow text inside
  the markers. The markers tell it what is quoted; they can't make it
  obey.

Chats, with the tools' results in them, are kept in this browser only,
as every chat is.

## Read web pages

The model gives an address, and gets the page's text: its title, its
words, a line for each block, and each link as `[text](address)` so it
can ask for the next page.

- **Through a proxy.** The service reads pages through a proxy of its
  own, started at the first read on a port of 127.0.0.1 and used by the
  tools alone. It is the same code as the internet access offer's
  proxy, and it refuses the same addresses: loopback, link-local, the
  ranges home and office networks use, and every other address that
  isn't public. It checks every address a name resolves to, and refuses
  port 25. A redirect to such an address is
  refused too.
- **Recorded.** The proxy records each request, with its method, host,
  path and status, in `tools/egress/sessions/chat-tools.jsonl` in the
  data folder, each line chained to the one before by its SHA-256.
  **Requests the tools made**, under the tool switches in Settings,
  shows the last 50. To record the path of an HTTPS request, the proxy
  reads inside its TLS, with a certificate authority it makes at each
  start that only the tools' own client trusts. The proxy checks each
  site's certificate against the operating system's roots. No header is
  recorded, and no body is kept.
- **Its limits.** The service reads at most 2 MiB of a page, in at most
  30 seconds, redirects included, and follows at most 5 redirects. It
  reads HTML and text, JSON and XML among them, and refuses other
  types, such as PDF and images. A model gets at most 12,000 characters
  of a page's text at a time. A longer page comes in parts, and the
  result says where the next part starts.
- **What it doesn't do.** It runs no script and loads nothing else from
  the page, so a page that builds its text with JavaScript gives little
  or nothing. It sends no cookie and no sign-in, so a page behind a
  login shows what a stranger sees.
- **Who sees the request.** The site sees this computer's IP address,
  and the address the model asked for. Tor and the 6529 AI network carry
  none of it.

## Search the web

Searching needs an API key from a search provider, made in your account
there. Without one there is no search tool.

1. Turn on **Search the web** in Settings.
2. Under it, pick the provider, **Brave Search** or **Tavily**, paste
   the key into **API key**, and press **Save the key**. The key box
   empties, and the page never shows the key again.

The model then searches with your key, and gets each result's title,
address and a short text, up to 10 results, each text at most 1,000
characters. To read a result's page it calls **Read a page**, when that
is on too.

- **Why these two.** Both have a plain HTTPS API that takes the key in a
  header, so the key never appears in an address or in the proxy's
  records. Both have a free allowance each month. Brave Search answers
  from an index of its own. Tavily answers with text taken from each
  page, made for models.
- **Where the key is.** In `keys/search-brave.key` or
  `keys/search-tavily.key` in the data folder, 0600 on Linux and macOS
  and under the data folder's ACL on Windows, as a closed model's key
  is. **Remove the key** deletes the file. A key for the other provider
  takes its place, and the first file is deleted.
- **Who sees the search.** The provider sees the search, this computer's
  IP address and your key, and counts the search against your account.
  The search goes from this computer through the tools' proxy, which
  records its host and path, the search words included, and never the
  key. Tor and the 6529 AI network carry none of it.
- **Its limits.** A search takes at most 20 seconds, and the service
  reads at most 2 MiB of the answer. A refused key, an answer of HTTP
  429 and other errors come back with the provider's own words, with
  anything like the key taken out.

## Work in a folder

Turn on **A folder** in Settings. In Chat, press **Folder** in the bar
above the messages, give the folder's full path, such as
`/home/you/project` or `C:\Users\you\Documents\project`, and press
**Use this folder**. The chat's models can then:

- list the files and folders in it, or in a folder inside it, up to 500
  entries a listing;
- read a text file in it, in parts of 12,000 characters, and at most its
  first 1 MiB. A file that isn't UTF-8 text, or holds a NUL byte, is
  refused;
- write a text file of at most 1 MiB, once you allow it. The write
  makes the file, or replaces it, and makes the folders it needs. Before you allow it, the card
  shows the change line by line: `- ` before a line that goes, `+ `
  before one that comes;
- delete a file, once you allow it. The card shows its size. The file
  doesn't go to the recycle bin or trash. No tool deletes a folder.

**Stop using it**, in the same box, takes the folder from the chat. The
service keeps a list of the folders picked, with their paths, in
`tools.json`, and the model reaches a folder only through a chat that
picked it.

What the service refuses, before it touches the disk:

- a path that is absolute, or holds `..`, a drive, a `:`, a control
  character or a Windows device name such as `CON` or `NUL`;
- a path that leads out of the folder once its links are followed, such
  as a link inside the folder to a folder outside it;
- any path into 6529 AI's data folder, which holds its keys;
- as the chat's folder: a path that isn't absolute, a whole disk such as
  `/` or `C:\`, your home folder itself, and a folder that is in the
  data folder or holds it.

The limits:

- **Everything in the folder.** A model reads any file in the folder you
  pick, and can send what it read to a site through a page read, which
  then asks you first. Pick a folder for the chat's work, not one that
  holds keys, passwords or other secrets.
- **Another program can race it.** The service checks a path, then reads
  or writes it. A program on this computer that swaps a folder inside
  the chat's folder for a link between the two steps can lead the read
  or write out of the folder.
- **It runs as the service.** Reads and writes have the service's rights
  on this computer: your account's on Windows and macOS. The Linux
  packages run the service as the `ai6529` user, which can't open a
  folder that user isn't allowed into.

### A folder on Linux

The Linux packages' unit, `6529-ai.service`, runs the service with
`ProtectSystem=strict` and `ProtectHome=yes`, and lets it write in one
place outside its data folder: `/var/lib/6529-ai-folders`. The folder box
offers that place first. **Make a folder there** makes one named after
the chat, such as `/var/lib/6529-ai-folders/plan-the-trip`, and picks
it. The install puts you in the place's group when you install with
`sudo`, from your next login, so you can open and change the files there
([linux.md](linux.md), "Chats' folders").

Anywhere else the service can read a folder that `ai6529` can read,
outside `/home`, and writes there fail with "Read-only file system". It
sees nothing under `/home`. To let it work in one folder under `/home`,
such as `/home/you/project`:

1. Let `ai6529` into the folder:

   ```bash
   sudo setfacl -m u:ai6529:x /home/you
   sudo setfacl -R -m u:ai6529:rwX /home/you/project
   sudo setfacl -R -d -m u:ai6529:rwX /home/you/project
   ```

2. Write a drop-in for the unit, `/etc/systemd/system/6529-ai.service.d/folder.conf`:

   ```ini
   [Service]
   ProtectHome=read-only
   ReadWritePaths=/home/you/project
   ```

3. Have systemd read it, and start the service again:

   ```bash
   sudo systemctl daemon-reload
   sudo systemctl restart 6529-ai
   ```

`ProtectHome=read-only` lets the service see every home folder, and read
what `ai6529` can read there. `ReadWritePaths` lets it write in that one
folder. To undo it, delete the drop-in, then run step 3 again.

## Run code

Turn on **VMs** on the Provider screen, so this computer runs sessions,
and **Run code** in Settings. A model can then ask to run Python or
shell code, and gets its exit code and output once you allow it.

- **One session for each chat.** The first run makes the chat's session
  from the image that fits this system. Where gVisor runs sessions on
  Linux, that is `this-computer`, this computer's own programs
  read-only. On a Mac or on Windows, it is the Debian 13 guest image the
  VM offer copies in. Later runs in the chat use the same session, so files
  it writes in `/workspace` stay for the next run. The session runs as
  user 1000, within the VM offer's limits for one session.
- **It stops by itself.** The service stops a chat's session after 15
  minutes without a run, and when you delete the chat. Its workspace
  goes with it. The Sessions section on the Provider screen shows it
  while it runs, named `chat-` and the chat's ID.
- **No internet unless you list hosts.** Under **Run code** in Settings,
  **Hosts code can reach** lists the hosts a session can reach, such as
  `pypi.org, files.pythonhosted.org`. Empty, it reaches none. A listed
  host is reached only while **Internet access** is on under Provider,
  through its proxy, which records each request. A changed list counts
  for the next session a chat starts.
- **Its limits.** A run takes at most 300 seconds, 60 unless the model
  asks for more, and at most 256 KiB of code. The model gets at most
  32 KiB of each of its output and its errors: the first and last 16 KiB
  of a longer one. A run past its time ends with an error, and its
  output is lost.
- **What it can't reach.** The session is a VM or a gVisor sandbox: it
  can't read this computer's files or the chat's folder, and reaches
  this computer's network only as the session rules say. The VM offer's
  own page for each system says what stands between a session and the
  computer: [linux.md](linux.md), [macos.md](macos.md) and
  [windows.md](windows.md).

## What a malicious page can still do

A page can hold text written to steer a model. The quoting tells the
model it is data; it can't stop a model from acting on it. A page can
try to get a model to:

- read another address with your words in it, such as
  `https://attacker.example/?q=` and part of your chat, and so send them
  to that site. Chat shows the address on the call's card, and the
  proxy records it. Press **Stop** if a model reads an address you
  don't expect. In a chat with a folder, each page read asks you first;
- ask to write a file with harmful content, such as a script that runs
  when you open the folder, or to delete one. The card shows the change
  or the file, and nothing happens until you allow it. Refuse what you
  didn't ask for;
- ask to run code that sends what the chat holds to a host on your list,
  or uses the session's time. The card shows the code before it runs;
- answer you with false or slanted text that the page supplied;
- keep calling tools until the limit of 10.

A file the model reads can hold the same kind of text, and can try the
same things. Nothing a page or a file says acts on this computer by
itself. The service runs a call only when the page asks for it.

## How it was tested

This build's service ran with the tools on, on AWS, under Linux, macOS
and Windows.

### Linux, in a browser

A c7i.8xlarge with 32 vCPUs and no GPU, under Ubuntu 24.04, had the
`0.1.0-rc.4` package installed, and this build's service, unit,
`setup.sh` and `folders.sh` laid over it. It served `qwen3-4b` on the
CPU with a context of 16,384 tokens, so each reply's cap was 4,096.
Run through `sudo`, `setup.sh` made `/var/lib/6529-ai-folders`, owned by
root and its group with mode 2770, and put `ai6529` and the user who ran
`sudo` in that group.

Headless Chromium, driven by Playwright, used the page:

- in Settings it turned on **Read web pages** and **A folder** with
  their switches;
- the model list showed "qwen3-4b (uses tools)", and the note under the
  message box said the model is small for tools;
- the folder box offered `/var/lib/6529-ai-folders`, and **Make a folder
  there** made a folder for the chat, owned by `ai6529` and the group,
  with mode 2770;
- asked to read `https://example.com/`, the model called **Read a
  page**, which asked first, since the chat had a folder. After **Read
  the page**, the answer named the page's title;
- asked to write a file, the model's call showed the file and its line,
  and **Write the file** made it. Asked for a second file, **Refuse**
  ran nothing: the card said "Refused" and no file appeared.

Before that, a Node.js script drove the page's own loop and stream
reader, `tools.js` and `stream.js`, against the same service, and played
the person:

- the model read `https://example.com/` and gave its title, and the
  tools' proxy recorded the request with HTTP 200;
- in a folder the user made in the place, it read a file, and wrote one
  after a yes. The service gave that file mode 0660 and the group, and
  the user then added a line to it. The delete it asked for was refused
  and didn't run. A path with `..` was refused. With the unit's drop-in
  above, the same script worked the same way in a folder under `/home`.
  Without it, in a folder under `/srv`, the read worked and the write
  failed with "Read-only file system";
- it ran Python in a gVisor session of the chat's own on the
  `this-computer` image, after a yes, and gave 2 to the power of 100.
  Code there that fetched `http://example.com/` got HTTP 403 from the
  proxy, since no host was listed, and the session stopped on request.

Then purge kept the place, which held folders, and said so. Once it was
empty, purge deleted it and its group.

Without a cap, the same request to run code once made `qwen3-4b` think
for over 13,000 tokens, at 7 to 16 tokens a second, without calling the
tool. With the cap, the page stops such a reply at 4,096 tokens and
offers **Go on**. No run hit the cap, so **Go on** was not clicked on
AWS.

### macOS and Windows, through the routes

A Python script drove the tools' routes, `/ai/v1/tools/*`, with the
owner token and no model, so it checks the service and not the page or
a model's calls. On an EC2 Mac with an Apple M1 and macOS 15.8.3, and on
Windows Server 2025 with nested virtualization, as a user who isn't an
administrator, it passed the same checks:

- it read `https://example.com/`, and the reply was quoted. A page on
  127.0.0.1 was refused with HTTP 403, and the tools' proxy recorded
  both;
- in a folder it picked, under the home folder on the Mac and at
  `C:\tools-e2e` on Windows, it listed, read, wrote and deleted. It got
  HTTP 400 for `../outside.txt`, `..\outside.txt`, `/etc/passwd`,
  `C:\Windows\win.ini` and `NUL`;
- it ran Python in a session of the chat's own: a VM on Apple's
  Virtualization framework on the Mac, and an OpenVMM VM on Windows.
  The run gave 2 to the power of 100, a second run found the first
  one's file, the code ran as user 1000, and a fetch of
  `http://example.com/` got HTTP 403. The session stopped on request.

Both ran debug builds. The first run started its session in 22 seconds
on the Mac and in 10 seconds on Windows.

Nobody has used the tools with a real search provider or Anthropic's
real API: their tests use stand-ins, below. Nobody has used the page
with tools on macOS or Windows, or with a model that calls tools on
those systems.

The service's tests read pages from stand-in sites on 127.0.0.1, over
plain HTTP and over HTTPS, through the tools' proxy. They check the
text, the quoting, the parts of a long page, the 2 MiB cut, the
30-second limit and the refused types, and that each request is
recorded. They pick a folder and list, read, write and delete in it.
Against a stand-in search API on 127.0.0.1, they keep a key, search in
each provider's shape, and check that no reply, log record or proxy
record holds the key. Nobody has searched Brave Search's or Tavily's
real API with this build. They check each refusal above: paths with
`..`, absolute paths, device names and a link out of the folder. They also check a write over 1 MiB,
a folder in place of a file, and the data folder as the chat's folder
or inside it. Against a stand-in sandbox, they run code in one session
per chat, with its code on standard input. They check the session's list
of hosts, the output limits, a run past its time, and that an idle
session stops by itself. With the
proxy's usual rules the same stand-ins are refused as non-public
addresses, and the refusal is recorded. The page's tests run the loop
against a scripted model: a call and its result, the step limit, a
failed call, an unknown tool and Stop. They also check that a write
waits for a yes and shows the change, and that a run shows its code
first. A refused call never reaches the service, and Stop during the
wait runs nothing.
