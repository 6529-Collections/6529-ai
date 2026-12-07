# Documents

| Page | What it holds | Kind |
| --- | --- | --- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | The processes, each crate, how a request flows, the data folder, and the trust model | Explanation |
| [specification.md](specification.md) | What 6529 AI does, in enough detail to build a second implementation. Each section says whether it is built | Reference |
| [updates.md](updates.md) | The signed release list, the update check, automatic updates and the updater: the format, what each system does, what you see, and each limit | Reference |
| [specification-numbers.tsv](specification-numbers.tsv) | Every number the specification reserves or proposes on the 6529 chain, with its section and status | Reference |
| [BUILDING.md](BUILDING.md) | Building the service and the engines, the config, and running on each platform | How-to |
| [TESTING.md](TESTING.md) | Every test suite, how to run it, and what the AWS smoke test checks | How-to |
| [install/windows.md](install/windows.md), [install/macos.md](install/macos.md), [install/linux.md](install/linux.md) | Installing 6529 AI from a release package, using it, and removing it | How-to |
| [install/getting-started.md](install/getting-started.md) | A first run on one computer: sign in, fetch and serve a model that fits, and chat | Tutorial |
| [install/use-the-network.md](install/use-the-network.md) | Using models that other providers serve, and what goes where | How-to |
| [install/tools.md](install/tools.md) | Tools in Chat: what each tool does and reaches, its limits, and what a malicious page can still do | How-to |
| [install/mcp.md](install/mcp.md) | MCP: letting apps such as Claude Desktop use 6529 AI's tools with an app key, answering their calls, and giving Chat the tools of your own MCP servers | How-to |
| [install/pytorch-models.md](install/pytorch-models.md) | Your own PyTorch image model: the image its session boots, the file that makes images, the catalog entry, and what its code can reach | How-to |
| [install/loras.md](install/loras.md) | Your own LoRAs for images: adding one, which models take which families, the API field, and what the service checks | How-to |
| [install/ipfs.md](install/ipfs.md) | Keeping the models you download in IPFS and sharing them: what it exposes, the storage limit, the firewall, and how to stop | How-to |
| [install/serve-and-offer.md](install/serve-and-offer.md) | Serving models on the network, what each offer does for others, the guard and the territory | How-to |
| [install/link-account.md](install/link-account.md) | Signing in to the page, and linking this computer's serving key to your 6529 account | How-to |
| [install/privacy.md](install/privacy.md) | What others see when you use or serve, what your computer does for them, and each limit | Explanation |
| [install/troubleshooting.md](install/troubleshooting.md) | What each message on the page means, and what fixes it | Reference |
| [champions.md](champions.md) | Founder-run champions: making one, what a wake does, the guards against poisoning, the knowledge stores and their encryption, the founder's controls, and each limit | Explanation |
| [champion-controls.md](champion-controls.md) | Internal control for champions, in short, and where the specification's section 13 describes it. Not built: a proposal that needs the chain | Explanation |
| [sleeping-sessions.md](sleeping-sessions.md) | Sessions that sleep with their memory and wake where they left off, on their provider or another: what is saved, who wakes them, the keys, and what each backend needs. Partly built, on Linux | Explanation |
| [sealed-champions.md](sealed-champions.md) | Sealed champions on the validators, in short, and where the specification's section 13 describes them. Not built: a proposal that needs the chain | Explanation |
| [roadmap.md](roadmap.md) | The work planned for the app after `0.1.0-rc.7`: serving models, sessions and tools, and what is being built now. Not built | Explanation |
| [models.md](models.md) | The models the example configs serve, with their engines, sizes and licenses | Reference |
| [benchmarks.md](benchmarks.md) | Chat, image, speech and session times measured on AWS machines with `6529-ai-cli bench`, what each number is, and how to run the suite yourself | Reference |
| [glossary.md](glossary.md) | The terms the code and the pages use, and what each one means | Reference |
| [ui-words.md](ui-words.md) | The rules for the words on the chat page's screens, and the words the account and network screens use | Reference |

Outside this folder: [SECURITY.md](../SECURITY.md) for reporting a
vulnerability and the known limits, and
[CONTRIBUTING.md](../CONTRIBUTING.md) for the rules a pull request
follows and how it is merged. [REVIEWING.md](../REVIEWING.md) gives a
reviewer's reading order, and [CODE_OF_CONDUCT.md](../CODE_OF_CONDUCT.md)
the code of conduct. [pins/](../pins/README.md) lists every pinned
download. [deploy/aws/](../deploy/aws/README.md) runs 6529
AI on AWS instances, alone or as a network, and
[deploy/release/](../deploy/release/README.md) builds the release
packages.

## Which one wins

Where a page and the specification disagree about what the code does, the
code is the fact and one of them is wrong: open an issue. Where they
disagree about what is not built yet, the specification wins.
