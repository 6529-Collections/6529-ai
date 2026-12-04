# Use OpenAI, Anthropic or Google models with your own key

6529 AI can pass your chats to a company's closed models, such as
OpenAI's, Anthropic's or Google's, or those of any OpenAI-compatible API,
with an API key from your own account there. Chat then lists those models
beside the ones running on this computer. You add a company in Settings,
choose which of its models Chat shows, and can remove it again.

**Your prompts and replies with these models go to that company.** The
company handles them under its own terms, at its own prices, on your key.
The 6529 AI service keeps nothing of them: this browser keeps the chat, as
it keeps every chat. The service sends each request from this computer
straight to the company's API over HTTPS. Tor and the 6529 AI network
carry none of it, so the company sees this computer's IP address. The one
exception is a proxy: when the service's environment sets `HTTPS_PROXY`
or `ALL_PROXY`, the request goes through that proxy.

## Before you start

- The page signed in. [getting-started.md](getting-started.md), step 1,
  shows how.
- An API key from the company, made in your account on its website. A
  key works with the company's API and is billed to your account there.
- For another OpenAI-compatible API: its base URL, the address before
  `/chat/completions`, such as the one its documents give for OpenAI's
  SDKs. It must start with `https://`. Plain `http://` works only for a
  server on this computer, at `127.0.0.1`, `[::1]` or `localhost`.

## 1. Add the company

1. Open **Settings**. The card **Models from other companies** is under
   **About**.
2. Under **Add a company's API**, pick the company in **Company**:
   **OpenAI**, **Anthropic**, **Google**, or **Another OpenAI-compatible
   API**. For another API, give it a **Name**, which Chat shows, and its
   **Base URL**.
3. Paste the key into **API key**, read the three lines under it, and
   press **Check and save the key**.

The service asks the company for its list of models, with your key, once.
If the company answers, the service keeps the key and the card shows the
company with **Key accepted**. The key box empties, and the page never
shows the key again.

If the company refuses the key, nothing is kept and the card says so, with
the company's own words after a colon:

```text
HTTP 400: <company> refused the key (HTTP 401): <what the company said>
```

The service takes out anything in the company's answer that looks like
the key, so `[key]` stands where it was. A company that doesn't answer
within 20 seconds, or can't be reached, gives an error that says which.

OpenAI, Anthropic and Google can each be added once. To change a key,
remove the company and add it again.

## 2. Choose the models Chat shows

After a company takes the key, its list of models opens, each with a box
to tick. A list of more than 10 models has a **Filter** box. Tick the
models you want and press **Show these in Chat**. **Choose models** opens
the list again later, read anew from the company, which also checks the
key.

Some lists say which models read images, and Chat marks those
"reads images": Anthropic's list does, and every Gemini model in
Google's list does. OpenAI's list, and those of other OpenAI-compatible
APIs, don't say. You can still attach an image to a chat with such a
model; the company answers or refuses it.

### New and retired models

The service reads each company's model list again by itself, as the next
section says. A model is new when the list didn't hold it the last time
you opened **Choose models**. The company's row counts them, such as
**3 new models from OpenAI.** **Choose models** marks them **New**, and
opening it clears the notice. A new model never joins Chat by itself.

A chosen model the company no longer lists is marked **No longer offered
by OpenAI**, on the row, in **Choose models** and in Chat's list of
models, where it reads `gpt-4 (no longer offered by OpenAI)`. A chat with
it gets the company's error if the company no longer serves it. It stays chosen until you untick
it, since a company's list can leave out a model for a while.

## The daily read

About a minute after the service starts, and then about once a day, the
service asks each company you added for its model list. It is one
request to the company's model-list endpoint, from this computer, with
your key.
The time of day is drawn at random, between 23.5 and 24.5 hours after
the read before, so installs that started together don't call together.
**The company sees this computer's IP address once a day this way, even
on a day nobody chats.** A read changes nothing you chose.

If the company refuses the key, the row shows **Key refused** with the
company's words, and Chat keeps the models until you remove the company
or add it with a new key. If the company can't be reached, or doesn't
answer within 20 seconds, nothing changes, and the next day's read tries
again. Removing the company stops its reads.

## 3. Chat

In **Chat**, the models appear after this computer's own, with the
company's name: `gpt-4o (OpenAI)`. While one of them is picked, a line
above the message box says where the messages go:

```text
Messages to this model go to OpenAI's API, on your key. The 6529 AI service keeps nothing of them.
```

Replies stream in as the company sends them. Attaching an image never
switches the chat to one of these models by itself.

Programs on this computer reach the same models through the API at `/v1`.
A model's ID there is the company's ID, a slash, and its name at the
company, such as `openai/gpt-4o`, `anthropic/claude-opus-5-5` or
`google/gemini-2.5-flash`. An app key made on **Keys** uses one only
when it names it, or when it names no models at all:

```bash
curl http://127.0.0.1:<port>/v1/chat/completions \
  -H "Authorization: Bearer <app key>" \
  -H "Content-Type: application/json" \
  -d '{"model": "openai/gpt-4o", "messages": [{"role": "user", "content": "Say hello"}]}'
```

Only `/v1/chat/completions` reaches these models. The other companies
get the request as your program sent it, tools and tool calls included,
with the company's own name for the model. Anthropic's models take text,
images and tools in OpenAI's shape: the service turns `tools`,
`tool_choice`, an assistant's `tool_calls` and each `tool` message into
Anthropic's tools, `tool_use` and `tool_result`, and Anthropic's
`tool_use` back into `tool_calls`. The older `functions` and
`function_call` are refused before anything is sent.

Anthropic's API wants a reply's thinking back, unchanged, with the
results of its tool calls, and OpenAI's shape has no place for it. So
the service keeps the content of the last 256 replies from Anthropic
that called tools, in memory, and sends a reply back whole when the next
request carries its calls. After a restart, or past 256, it sends the
calls without their thinking.

## Remove a company

On the company's row, press **Remove**, then **Remove** again. Its models
leave Chat at once and the service deletes its key file. The key itself
still works at the company until you revoke it in your account there.

## Where the key is kept

The service keeps each key in its own file in the data folder,
`keys/upstream-<id>.key`, and the companies and chosen models in
`upstreams.json` beside it, which never holds a key.

| System | The key file | Who can read it |
| --- | --- | --- |
| Windows | `%LOCALAPPDATA%\6529-ai\keys\upstream-<id>.key` | Your account, SYSTEM and Administrators, through the data folder's ACL |
| macOS | `~/Library/Application Support/6529-ai/keys/upstream-<id>.key` | Your account: the file is 0600 |
| Linux | `/var/lib/6529-ai/keys/upstream-<id>.key` | The service's user, `ai6529`: the file is 0600 |

On Windows the service sets the data folder's ACL again before it writes
a key, and keeps no key when that fails. The key is a plain file, not
encrypted: any program that runs as that account, an administrator, and a
backup of the data folder can read it. [SECURITY.md](../../SECURITY.md)
lists the other limits.

These models serve this computer alone. The 6529 AI network never offers
them to other computers, and a gateway's public address doesn't list
them.

## What was tested

Tests on Windows run the service's API against a stand-in company on
`127.0.0.1` that answers as OpenAI's and Anthropic's APIs do, with
made-up keys. They cover the key check, the key file and its permissions,
streaming, app keys, removal, a company that fails or doesn't answer, and
that no key reaches a log line or a reply. They ran on Windows, and CI
runs them on Linux and macOS too. By hand on Windows Server 2025, the page added a stand-in
OpenAI-compatible API, chose two of its models, and chatted with one.
The release testing of `0.1.0-rc.4` did the same through the API on the
signed Windows installer, the signed Mac app and the amd64 `.deb`. Each
added a stand-in company on `127.0.0.1`, chatted with one of its models
whole and streamed, and removed the company. The company saw the
person's key on every request, and the key file was gone afterwards.
Nobody has used a real key from OpenAI, Anthropic or Google with 6529 AI,
so the shapes of their answers come from their documentation.
