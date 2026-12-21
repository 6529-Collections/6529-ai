//! The 6529 AI command line.
//!
//! Every command but `probe`, `registry build`, `gguf check` and `bench
//! table` talks to the running service, with the owner token from
//! `run/api.json`, after checking the service's identity so the token never
//! goes to an impostor on the port. `probe` reads this machine directly,
//! `registry build` reads and writes files, and `gguf check` and `bench
//! table` read files. `mcp` sends an MCP client's messages to the service
//! with an app key, never the owner token.

#[cfg(feature = "test-wallet")]
mod account;
mod bench;
mod chain;
use chain::SendArgs;
mod gguf;
mod mcp;
mod network;
mod open;
mod registry;
mod service;
mod update;
mod updater;

use std::path::PathBuf;
use std::process::ExitCode;

use ai_api::ApiInfo;
use ai_types::{MachineProfile, OfferStatus, OfferSuggestion};
use serde_json::{json, Value};

const USAGE: &str = "usage: 6529-ai-cli [--data DIR] COMMAND

Commands:
  status                       the service, its engines and the machine
  models                       the models it serves
  keys list                    app keys (API keys in gateway mode)
  keys create NAME [--models a,b] [--days N] [--origin URL]... [--mcp]
        [--metrics]
                               make a key; it is shown once. --mcp lets it
                               use this computer's tools over MCP. --metrics
                               lets it read GET /metrics, and then it uses
                               no model unless --models names some
  keys revoke ID               revoke a key
  offers                       the machine, the offers it suits, and each
                               offer's state in the service
  probe                        what this machine has, and the offers it suits
  open [--print]               a one-time link that signs a browser in to
                               the page, printed and opened in the default
                               browser; --print prints it only
  service [--json]             whether the service runs, and the models it
                               serves, as its menu bar or tray icon shows
                               them; --json for the icons
  stop                         stop the service: your LaunchAgent on a Mac,
                               the scheduled task \\6529 AI\\Service on
                               Windows. It starts again with start, at your
                               next login on a Mac, or when Windows starts
  start                        start the service again
  registry list [--kind K] [--output O] [--served | --not-served]
                               the models in the registry the config names
  registry fetch NAME          fetch a registry model's files, and print
                               the progress until it ends
  registry serve NAME [--off | --anyway]
                               serve a registry model here, or stop;
                               --anyway starts it even when it doesn't fit
                               the memory this computer gives models
  registry build --tsv FILE --meta DIR --out DIR
                               write a registry's manifests and index from
                               a pins table and a metadata file per model;
                               needs no service
  gguf check FILE [--size BYTES]
                               check that a GGUF file's tensors fill it by
                               the pinned llama.cpp's type sizes, as the
                               service does before it starts llama.cpp;
                               FILE may be the header alone, with --size
                               the whole file's length; needs no service
  network                      the 6529 AI network as this computer sees it:
                               the entry others list it with in providers,
                               the providers it lists, its peers, and the
                               models they offer
  chain                        the 6529 chain as the service
                               read it last: its rule version and what it
                               runs; [chain] in the config turns it on
  chain providers              the provider records on the chain
  chain models                 the model registry's entries on the chain
  chain draft provider|grant|model --account ADDRESS [--model NAME]
                               draft this computer's provider record, the
                               grant of its serving key, or a registry
                               model's entry, and print the typed data the
                               account's wallet signs
  chain export provider|grant|model --account ADDRESS [--model NAME]
                    [--out FILE]
                               write the same transaction as a file that
                               another wallet's page, such as 6529.io's,
                               posts from; printed without --out
  chain submit TXID SIGNATURE  send a draft the wallet signed
  chain wallet                 the wallet this computer keeps for the chain:
                               its address, $fake6529 balance and held
                               credits, and this computer's provider record
  chain wallet create|unlock   make a wallet, or open it; reads the
                               passphrase from standard input
  chain wallet import FILE     seal the secret key in FILE as the wallet;
                               reads the passphrase from standard input
  chain wallet lock            forget the unlocked key
  chain wallet provider [--wait]
                               put this computer on the chain with the
                               wallet: the authorization of its serving
                               key, its provider record and the grant
  chain wallet send claim|model|transfer|open|collect|close
                    [--model NAME] [--to ADDRESS --amount AMOUNT [--days N | --hours N]]
                    [--channel ID]
                               sign and send one transaction: a claim of
                               held credits, a model's entry, $fake6529, a
                               payment channel to a provider, a claim of a
                               channel's best voucher, or a channel's close
  chain channels               the payment channels this computer opened,
                               and those that pay it
  update check                 check for a newer release now, and say what
                               6529's release list offers this computer
  update check --feed FILE     check a release list, FILE and FILE.sig beside
                               it, with the keys built into this program;
                               needs no service
  update auto [on|off]         whether updates install by themselves, and
                               turn that on or off
  update now                   download and install the newest release now
                               when checks and automatic updates are on
  update install-ready         one run of the updater, as the system runs it:
                               as SYSTEM on Windows, root on Linux, you on a
                               Mac
  update check-disk-image FILE the Mac updater's check of a disk image:
                               Gatekeeper accepts it as notarized; needs no
                               service, and for a stapled disk image no
                               developer tools and no network
  mcp [--key-file FILE] [--url URL]
                               an MCP server on standard input and output,
                               for an MCP client that starts servers as
                               commands: it carries each message to the
                               service's /mcp with the app key that
                               AI_6529_MCP_KEY or FILE holds, a key made
                               with MCP allowed
  bench [--out FILE] [--chat M,M] [--image M] [--speech M] [--audio WAV]
        [--streams 1,8,32] [--tokens N] [--sessions N] [--wakes N]
        [--build-info FILE] [--no-serve] [--skip chat,image,speech,sessions]
        [--turns N] [--answers] [--label NAME]
                               run the benchmark suite against the service
                               and write its results to one JSON file
                               (docs/benchmarks.md); it serves each model,
                               one at a time, unless --no-serve. --wakes 0
                               starts sessions and puts none to sleep.
                               --turns has each chat model hold a
                               conversation of N turns, up to 6, and
                               --answers asks it 50 fixed questions;
                               --label names the run's settings
  bench table FILE...          the results of bench files as Markdown
                               tables; needs no service

The data folder is --data, else AI_6529_DATA, else the platform's
application data folder.";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Status,
    Models,
    KeysList,
    KeysCreate {
        name: String,
        models: Option<Vec<String>>,
        days: Option<i64>,
        origins: Vec<String>,
        mcp: bool,
        metrics: bool,
    },
    KeysRevoke {
        id: i64,
    },
    Offers,
    Probe,
    Open {
        print_only: bool,
    },
    Service {
        json: bool,
    },
    Stop,
    Start,
    RegistryList(registry::Filter),
    RegistryFetch {
        name: String,
    },
    RegistryServe {
        name: String,
        on: bool,
        anyway: bool,
    },
    RegistryBuild {
        tsv: PathBuf,
        meta: PathBuf,
        out: PathBuf,
    },
    GgufCheck {
        file: PathBuf,
        size: Option<u64>,
    },
    #[cfg(feature = "test-wallet")]
    LinkTestWallet {
        secret: PathBuf,
    },
    Network,
    Chain,
    ChainProviders,
    ChainModels,
    ChainDraft {
        action: String,
        account: String,
        model: Option<String>,
    },
    ChainExport {
        action: String,
        account: String,
        model: Option<String>,
        out: Option<PathBuf>,
    },
    ChainWallet,
    ChainWalletOpen {
        how: &'static str,
        secret: Option<PathBuf>,
    },
    ChainWalletLock,
    ChainWalletProvider {
        wait: bool,
    },
    ChainWalletSend(SendArgs),
    ChainChannels,
    ChainSubmit {
        tx_id: String,
        signature: String,
    },
    #[cfg(feature = "test-wallet")]
    ChainRegister {
        secret: PathBuf,
        models: Vec<String>,
    },
    UpdateCheck {
        feed: Option<PathBuf>,
    },
    UpdateAuto {
        set: Option<bool>,
    },
    UpdateNow,
    UpdateInstallReady,
    UpdateCheckDiskImage {
        file: PathBuf,
    },
    Mcp {
        url: Option<String>,
        key_file: Option<PathBuf>,
    },
    Bench(bench::Options),
    BenchTable {
        files: Vec<PathBuf>,
    },
}

/// The usage text, with `account link-test-wallet` in builds that have it.
fn usage() -> String {
    #[cfg(feature = "test-wallet")]
    {
        let line = "                               models they offer
";
        let extra = concat!(
            "  account link-test-wallet FILE
",
            "                               link this computer's serving key to the test
",
            "                               account whose wallet secret FILE holds, 64
",
            "                               hex digits; for test machines only, with a
",
            "                               throwaway account that holds nothing
",
            "  chain register FILE [--model NAME]...
",
            "                               put this computer's provider record, its
",
            "                               serving key and each model on the chain,
",
            "                               signed with the test account's secret in FILE
",
        );
        USAGE.replacen(line, &format!("{line}{extra}"), 1)
    }
    #[cfg(not(feature = "test-wallet"))]
    USAGE.to_string()
}

#[derive(Debug, PartialEq, Eq)]
struct Args {
    data: Option<PathBuf>,
    command: Command,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut data = None;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data" => data = Some(PathBuf::from(it.next().ok_or("--data needs a folder")?)),
            _ => rest.push(a.as_str()),
        }
    }
    let command = match rest.as_slice() {
        ["status"] => Command::Status,
        ["models"] => Command::Models,
        ["offers"] => Command::Offers,
        ["probe"] => Command::Probe,
        ["open"] => Command::Open { print_only: false },
        ["open", "--print"] => Command::Open { print_only: true },
        ["service"] => Command::Service { json: false },
        ["service", "--json"] => Command::Service { json: true },
        ["stop"] => Command::Stop,
        ["start"] => Command::Start,
        ["keys", "list"] => Command::KeysList,
        ["keys", "revoke", id] => Command::KeysRevoke { id: id.parse().map_err(|_| format!("{id} is not a key id"))? },
        ["keys", "create", name, opts @ ..] => {
            let mut models = None;
            let mut days = None;
            let mut origins = Vec::new();
            let mut mcp = false;
            let mut metrics = false;
            let mut o = opts.iter();
            while let Some(flag) = o.next() {
                if *flag == "--mcp" {
                    mcp = true;
                    continue;
                }
                if *flag == "--metrics" {
                    metrics = true;
                    continue;
                }
                let mut value = || o.next().copied().ok_or(format!("{flag} needs a value"));
                match *flag {
                    "--models" => {
                        models = Some(
                            value()?.split(',').map(str::trim).filter(|m| !m.is_empty()).map(String::from).collect(),
                        )
                    }
                    "--days" => days = Some(value()?.parse().map_err(|_| "--days takes a whole number")?),
                    "--origin" => origins.push(value()?.to_string()),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            if metrics && models.is_none() {
                models = Some(Vec::new());
            }
            Command::KeysCreate { name: name.to_string(), models, days, origins, mcp, metrics }
        }
        ["mcp", opts @ ..] => {
            let mut url = None;
            let mut key_file = None;
            let mut o = opts.iter();
            while let Some(flag) = o.next() {
                let mut value = || o.next().copied().ok_or(format!("{flag} needs a value"));
                match *flag {
                    "--url" => url = Some(value()?.to_string()),
                    "--key-file" => key_file = Some(PathBuf::from(value()?)),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            Command::Mcp { url, key_file }
        }
        ["registry", "list", opts @ ..] => {
            let mut filter = registry::Filter::default();
            let mut o = opts.iter();
            while let Some(flag) = o.next() {
                let mut value = || o.next().map(|v| v.to_string()).ok_or(format!("{flag} needs a value"));
                match *flag {
                    "--kind" => filter.kind = Some(value()?),
                    "--output" => filter.output = Some(value()?),
                    "--served" => filter.served = Some(true),
                    "--not-served" => filter.served = Some(false),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            Command::RegistryList(filter)
        }
        ["registry", "fetch", name] => Command::RegistryFetch { name: name.to_string() },
        ["registry", "serve", name] => Command::RegistryServe { name: name.to_string(), on: true, anyway: false },
        ["registry", "serve", name, "--off"] => {
            Command::RegistryServe { name: name.to_string(), on: false, anyway: false }
        }
        ["registry", "serve", name, "--anyway"] => {
            Command::RegistryServe { name: name.to_string(), on: true, anyway: true }
        }
        ["registry", "build", opts @ ..] => {
            let (mut tsv, mut meta, mut out) = (None, None, None);
            let mut o = opts.iter();
            while let Some(flag) = o.next() {
                let value = Some(PathBuf::from(o.next().ok_or(format!("{flag} needs a value"))?));
                match *flag {
                    "--tsv" => tsv = value,
                    "--meta" => meta = value,
                    "--out" => out = value,
                    other => return Err(format!("unknown option {other}")),
                }
            }
            match (tsv, meta, out) {
                (Some(tsv), Some(meta), Some(out)) => Command::RegistryBuild { tsv, meta, out },
                _ => return Err("registry build needs --tsv, --meta and --out".into()),
            }
        }
        ["gguf", "check", file] => Command::GgufCheck { file: PathBuf::from(file), size: None },
        ["gguf", "check", file, "--size", size] => Command::GgufCheck {
            file: PathBuf::from(file),
            size: Some(size.parse().map_err(|_| format!("--size takes a number of bytes, not {size}"))?),
        },
        #[cfg(feature = "test-wallet")]
        ["account", "link-test-wallet", file] => Command::LinkTestWallet { secret: PathBuf::from(file) },
        ["network"] => Command::Network,
        ["chain"] => Command::Chain,
        ["chain", "providers"] => Command::ChainProviders,
        ["chain", "models"] => Command::ChainModels,
        ["chain", verb @ ("draft" | "export"), action, opts @ ..] => {
            if !["provider", "grant", "model"].contains(action) {
                return Err(format!("chain {verb} {action}: provider, grant or model"));
            }
            let (mut account, mut model, mut out) = (None, None, None);
            let mut o = opts.iter();
            while let Some(flag) = o.next() {
                let value = o.next().map(|v| v.to_string()).ok_or(format!("{flag} needs a value"))?;
                match *flag {
                    "--account" => account = Some(value),
                    "--model" => model = Some(value),
                    "--out" if *verb == "export" => out = Some(PathBuf::from(value)),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            let account = account.ok_or_else(|| format!("chain {verb} needs --account, the wallet's address"))?;
            if (*action == "model") != model.is_some() {
                return Err(format!("chain {verb} model needs --model NAME, and only it takes one"));
            }
            let action = action.to_string();
            if *verb == "export" {
                Command::ChainExport { action, account, model, out }
            } else {
                Command::ChainDraft { action, account, model }
            }
        }
        ["chain", "wallet"] => Command::ChainWallet,
        ["chain", "wallet", "create"] => Command::ChainWalletOpen { how: "create", secret: None },
        ["chain", "wallet", "unlock"] => Command::ChainWalletOpen { how: "unlock", secret: None },
        ["chain", "wallet", "import", file] => {
            Command::ChainWalletOpen { how: "import", secret: Some(PathBuf::from(file)) }
        }
        ["chain", "wallet", "lock"] => Command::ChainWalletLock,
        ["chain", "wallet", "provider"] => Command::ChainWalletProvider { wait: false },
        ["chain", "wallet", "provider", "--wait"] => Command::ChainWalletProvider { wait: true },
        ["chain", "channels"] => Command::ChainChannels,
        ["chain", "wallet", "send", action, opts @ ..] => {
            const ACTIONS: [&str; 8] = ["claim", "model", "transfer", "provider", "grant", "open", "collect", "close"];
            if !ACTIONS.contains(action) {
                return Err(format!("chain wallet send {action}: one of {}", ACTIONS.join(", ")));
            }
            let mut s = SendArgs { action: action.to_string(), ..SendArgs::default() };
            let mut o = opts.iter();
            while let Some(flag) = o.next() {
                let value = o.next().map(|v| v.to_string()).ok_or(format!("{flag} needs a value"))?;
                match *flag {
                    "--model" => s.model = Some(value),
                    "--to" => s.to = Some(value),
                    "--amount" => s.amount = Some(value),
                    "--channel" => s.channel = Some(value),
                    "--days" => {
                        s.days = Some(value.parse().map_err(|_| format!("--days takes a number, not {value}"))?)
                    }
                    "--hours" => {
                        s.hours = Some(value.parse().map_err(|_| format!("--hours takes a number, not {value}"))?)
                    }
                    other => return Err(format!("unknown option {other}")),
                }
            }
            // Each action and the options it takes, and no other.
            let takes: &[&str] = match *action {
                "model" => &["model"],
                "transfer" => &["to", "amount"],
                "open" => &["to", "amount", "days?", "hours?"],
                "collect" | "close" => &["channel"],
                _ => &[],
            };
            let given = [
                ("model", s.model.is_some()),
                ("to", s.to.is_some()),
                ("amount", s.amount.is_some()),
                ("channel", s.channel.is_some()),
                ("days", s.days.is_some()),
                ("hours", s.hours.is_some()),
            ];
            for (name, there) in given {
                let wanted = takes.contains(&name);
                let optional = takes.contains(&format!("{name}?").as_str());
                if (wanted && !there) || (!wanted && !optional && there) {
                    let list: Vec<String> = takes.iter().map(|t| format!("--{}", t.trim_end_matches('?'))).collect();
                    return Err(format!(
                        "chain wallet send {action} takes {}",
                        if list.is_empty() { "no option".into() } else { list.join(", ") }
                    ));
                }
            }
            Command::ChainWalletSend(s)
        }
        ["chain", "submit", tx_id, signature] => {
            Command::ChainSubmit { tx_id: tx_id.to_string(), signature: signature.to_string() }
        }
        #[cfg(feature = "test-wallet")]
        ["chain", "register", file, opts @ ..] => {
            let mut models = Vec::new();
            let mut o = opts.iter();
            while let Some(flag) = o.next() {
                match *flag {
                    "--model" => models.push(o.next().ok_or("--model needs a value")?.to_string()),
                    other => return Err(format!("unknown option {other}")),
                }
            }
            Command::ChainRegister { secret: PathBuf::from(file), models }
        }
        ["update", "check"] => Command::UpdateCheck { feed: None },
        ["update", "check", "--feed", file] => Command::UpdateCheck { feed: Some(PathBuf::from(file)) },
        ["update", "auto"] => Command::UpdateAuto { set: None },
        ["update", "auto", "on"] => Command::UpdateAuto { set: Some(true) },
        ["update", "auto", "off"] => Command::UpdateAuto { set: Some(false) },
        ["update", "now"] => Command::UpdateNow,
        ["update", "install-ready"] => Command::UpdateInstallReady,
        ["update", "check-disk-image", file] => Command::UpdateCheckDiskImage { file: PathBuf::from(file) },
        ["bench", "table"] => return Err("bench table needs one or more files".into()),
        ["bench", "table", files @ ..] => Command::BenchTable { files: files.iter().map(PathBuf::from).collect() },
        ["bench", opts @ ..] => Command::Bench(bench::parse(opts)?),
        [] => return Err("no command".into()),
        other => return Err(format!("unknown command: {}", other.join(" "))),
    };
    Ok(Args { data, command })
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", usage());
        return ExitCode::SUCCESS;
    }
    if argv.iter().any(|a| a == "--version" || a == "-V") {
        println!("6529-ai-cli {}", env!("CARGO_PKG_VERSION"));
        #[cfg(feature = "test-feed")]
        println!("{}", ai_releases::TEST_FEED_MARK);
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("6529-ai-cli: {e}\n\n{}", usage());
            return ExitCode::from(2);
        }
    };
    let result = if args.command == Command::Probe {
        let profile = ai_probe::probe();
        let suggestions = ai_probe::suggest(&profile);
        Ok(probe_text(&profile, &suggestions))
    } else if let Command::RegistryBuild { tsv, meta, out } = &args.command {
        registry::build(tsv, meta, out)
    } else if let Command::GgufCheck { file, size } = &args.command {
        gguf::check(file, *size)
    } else if let Command::BenchTable { files } = &args.command {
        bench::table(files)
    } else if let Command::UpdateCheck { feed: Some(file) } = &args.command {
        update::check_feed(file)
    } else if args.command == Command::UpdateInstallReady {
        update::install_ready()
    } else if let Command::UpdateCheckDiskImage { file } = &args.command {
        update::check_disk_image(file)
    } else if args.command == Command::Stop {
        let data = args.data.clone().unwrap_or_else(ai_api::default_data_dir);
        let pid = ai_api::read_api_info(&data).ok().map(|i| i.pid);
        service::stop(&service::Platform::here(), &service::System, pid)
    } else if args.command == Command::Start {
        service::start(&service::Platform::here(), &service::System)
    } else if let Command::Mcp { url, key_file } = args.command {
        // Standard output carries the protocol, so nothing else is printed
        // on it.
        let data = args.data.unwrap_or_else(ai_api::default_data_dir);
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(mcp::run(&data, url, key_file)).map(|()| String::new()),
            Err(e) => Err(format!("cannot start the async runtime: {e}")),
        }
    } else if let Command::Service { json } = args.command {
        let data = args.data.unwrap_or_else(ai_api::default_data_dir);
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => Ok(rt.block_on(service_text(&data, json))),
            Err(e) => Err(format!("cannot start the async runtime: {e}")),
        }
    } else {
        let data = args.data.unwrap_or_else(ai_api::default_data_dir);
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(remote(&data, args.command)),
            Err(e) => Err(format!("cannot start the async runtime: {e}")),
        }
    };
    match result {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("6529-ai-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Api {
    info: ApiInfo,
    client: reqwest::Client,
}

impl Api {
    async fn connect(data: &std::path::Path) -> Result<Api, String> {
        let info = ai_api::read_api_info(data).map_err(|e| e.to_string())?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        let challenge: [u8; 32] = ai_store::random_bytes(32).try_into().expect("32 bytes");
        let url = format!("{}/ai/v1/identity?challenge={}", info.url, hex(&challenge));
        let answer: Value = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("cannot reach the service at {}: {e}", info.url))?
            .json()
            .await
            .map_err(|e| format!("the service at {} answered oddly: {e}", info.url))?;
        if answer["hmac"].as_str() != Some(ai_api::identity_hmac(&info.token, &challenge).as_str()) {
            return Err(format!(
                "the program at {} failed the identity check, so the token was not sent; is 6529-ai still running?",
                info.url
            ));
        }
        Ok(Api { info, client })
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        self.call_coded(method, path, body).await.map_err(|(_, m)| m)
    }

    /// As [`Api::call`], with the service's error code beside the message;
    /// the code is empty when the service didn't answer one.
    async fn call_coded(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, (String, String)> {
        let mut rb = self.client.request(method, format!("{}{path}", self.info.url)).bearer_auth(&self.info.token);
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        let r = rb.send().await.map_err(|e| (String::new(), format!("request failed: {e}")))?;
        let status = r.status();
        let v: Value = r.json().await.map_err(|e| (String::new(), format!("the reply is not JSON: {e}")))?;
        if !status.is_success() {
            let msg = v["error"]["message"].as_str().unwrap_or("no message");
            let code = v["error"]["code"].as_str().unwrap_or("").to_string();
            return Err((code, format!("{msg} (HTTP {})", status.as_u16())));
        }
        Ok(v)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn remote(data: &std::path::Path, command: Command) -> Result<String, String> {
    let api = Api::connect(data).await?;
    let get = reqwest::Method::GET;
    match command {
        Command::Status => {
            let mut out = status_text(&api.call(get.clone(), "/ai/v1/status", None).await?);
            if let Some(l) = api.call(get, "/ai/v1/update", None).await.ok().as_ref().and_then(update::status_line) {
                out.push('\n');
                out.push_str(&l);
            }
            Ok(out)
        }
        Command::Models => Ok(models_text(&api.call(get, "/v1/models", None).await?)),
        Command::KeysList => Ok(keys_text(&api.call(get, "/ai/v1/keys", None).await?, ai_store::now_unix())),
        Command::KeysCreate { name, models, days, origins, mcp, metrics } => {
            let mut body = json!({"name": name, "origins": origins, "mcp": mcp});
            if let Some(m) = models {
                body["models"] = json!(m);
            }
            if metrics {
                body["metrics"] = json!(true);
            }
            if let Some(d) = days {
                body["expiresInDays"] = json!(d);
            }
            let made = api.call(reqwest::Method::POST, "/ai/v1/keys", Some(body)).await?;
            Ok(format!(
                "key {}  {}\n  {}\nexpires {} UTC. It is shown only now: keep it somewhere safe.\n",
                made["id"],
                made["name"].as_str().unwrap_or(""),
                made["key"].as_str().unwrap_or(""),
                ai_store::utc_text(made["expiresAt"].as_i64().unwrap_or(0)),
            ))
        }
        Command::KeysRevoke { id } => {
            let k = api.call(reqwest::Method::DELETE, &format!("/ai/v1/keys/{id}"), None).await?;
            Ok(format!("revoked key {} ({})\n", k["id"], k["name"].as_str().unwrap_or("")))
        }
        Command::Offers => offers_text(&api.call(get, "/ai/v1/offers", None).await?),
        Command::Open { print_only } => {
            let r = api.call(reqwest::Method::POST, "/ai/v1/session/login-url", None).await?;
            let link = r["url"].as_str().ok_or("the service's answer has no link")?;
            open::check_link(&api.info.url, link)?;
            let opened = (!print_only).then(|| open::open_browser(link));
            Ok(open::words(link, opened))
        }
        Command::RegistryList(filter) => {
            Ok(registry::list_text(&api.call(get, &format!("/ai/v1/registry{}", filter.query()), None).await?))
        }
        Command::RegistryFetch { name } => registry::fetch(&api, &name).await,
        Command::RegistryServe { name, on, anyway } => registry::serve(&api, &name, on, anyway).await,
        #[cfg(feature = "test-wallet")]
        Command::LinkTestWallet { secret } => account::link_test_wallet(&api, &secret).await,
        Command::Network => Ok(network::text(&api.call(get, "/ai/v1/network", None).await?)),
        Command::Chain => Ok(chain::status_text(&api.call(get, "/ai/v1/chain", None).await?)),
        Command::ChainProviders => Ok(chain::providers_text(&api.call(get, "/ai/v1/chain/providers", None).await?)),
        Command::ChainModels => Ok(chain::models_text(&api.call(get, "/ai/v1/chain/models", None).await?)),
        Command::ChainDraft { action, account, model } => chain::draft(&api, &action, &account, model.as_deref()).await,
        Command::ChainExport { action, account, model, out } => {
            chain::export(&api, &action, &account, model.as_deref(), out.as_deref()).await
        }
        Command::ChainSubmit { tx_id, signature } => chain::submit(&api, &tx_id, &signature).await,
        Command::ChainWallet => Ok(chain::wallet_text(&api.call(get, "/ai/v1/chain/wallet", None).await?)),
        Command::ChainWalletOpen { how, secret } => chain::wallet_open(&api, how, secret.as_deref()).await,
        Command::ChainWalletLock => {
            api.call(reqwest::Method::POST, "/ai/v1/chain/wallet/lock", Some(serde_json::json!({}))).await?;
            Ok("the wallet is locked\n".into())
        }
        Command::ChainWalletProvider { wait } => chain::wallet_provider(&api, wait).await,
        Command::ChainWalletSend(s) => chain::wallet_send(&api, &s).await,
        Command::ChainChannels => Ok(chain::channels_text(&api.call(get, "/ai/v1/chain/channels", None).await?)),
        #[cfg(feature = "test-wallet")]
        Command::ChainRegister { secret, models } => chain::register(&api, &secret, &models).await,
        Command::UpdateCheck { feed: None } => update::check(&api).await,
        Command::UpdateAuto { set } => update::auto(&api, set).await,
        Command::UpdateNow => update::now(&api).await,
        Command::Bench(options) => bench::run(&bench::Service::new(data, api), &options).await,
        Command::Probe
        | Command::RegistryBuild { .. }
        | Command::GgufCheck { .. }
        | Command::BenchTable { .. }
        | Command::UpdateCheck { feed: Some(_) }
        | Command::UpdateInstallReady
        | Command::UpdateCheckDiskImage { .. }
        | Command::Service { .. }
        | Command::Stop
        | Command::Start
        | Command::Mcp { .. } => {
            unreachable!("these need no service")
        }
    }
}

/// `service`: asks the service first, and the system only when the
/// service doesn't answer within 10 seconds.
async fn service_text(data: &std::path::Path, json: bool) -> String {
    let platform = service::Platform::here();
    let asked = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let api = Api::connect(data).await?;
        let models = api.call(reqwest::Method::GET, "/v1/models", None).await?;
        let update = api.call(reqwest::Method::GET, "/ai/v1/update", None).await.ok();
        Ok::<_, String>(service::Found::from_answers(&models, update.as_ref()))
    })
    .await;
    let found = match asked {
        Ok(Ok(f)) => f,
        _ => service::Found::from_managed(service::managed(&platform, &service::System)),
    };
    if json {
        format!("{}\n", found.json(&platform))
    } else {
        found.text(&platform)
    }
}

/// Columns padded to their widest cell, two spaces apart.
fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(c.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut s = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i + 1 == cells.len() {
                s.push_str(c);
            } else {
                s.push_str(&format!("{c:<w$}  ", w = widths[i]));
            }
        }
        s.trim_end().to_string() + "\n"
    };
    let mut out = line(headers.to_vec());
    for r in rows {
        out.push_str(&line(r.iter().map(String::as_str).collect()));
    }
    out
}

fn s(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn status_text(v: &Value) -> String {
    let up = v["uptimeSeconds"].as_u64().unwrap_or(0);
    let mut out = format!(
        "6529-ai {}, {} mode, pid {}, up {} h {} min\n\n",
        s(&v["version"]),
        s(&v["mode"]),
        s(&v["pid"]),
        up / 3600,
        up / 60 % 60
    );
    let rows: Vec<Vec<String>> = v["engines"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    vec![
                        s(&e["model"]),
                        s(&e["modality"]),
                        s(&e["engine"]),
                        s(&e["state"]),
                        e["restarts"].as_u64().unwrap_or(0).to_string(),
                        s(&e["detail"]),
                    ]
                })
                .collect()
        })
        .unwrap_or_default();
    out.push_str(&table(&["MODEL", "MODALITY", "ENGINE", "STATE", "RESTARTS", "DETAIL"], &rows));
    out
}

fn models_text(v: &Value) -> String {
    let rows: Vec<Vec<String>> = v["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| {
                    let caps: Vec<String> =
                        m["capabilities"].as_array().map(|c| c.iter().map(s).collect()).unwrap_or_default();
                    vec![s(&m["id"]), s(&m["modality"]), s(&m["owned_by"]), s(&m["state"]), caps.join(",")]
                })
                .collect()
        })
        .unwrap_or_default();
    table(&["ID", "MODALITY", "OWNED BY", "STATE", "CAPABILITIES"], &rows)
}

fn keys_text(v: &Value, now: i64) -> String {
    let rows: Vec<Vec<String>> = v["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|k| {
                    let expires = k["expiresAt"].as_i64().unwrap_or(0);
                    let state = if !k["revokedAt"].is_null() {
                        "revoked"
                    } else if expires <= now {
                        "expired"
                    } else {
                        "live"
                    };
                    let models = match k["models"].as_array() {
                        Some(m) if m.is_empty() => "none".into(),
                        Some(m) => m.iter().map(s).collect::<Vec<_>>().join(","),
                        None => "all".into(),
                    };
                    vec![s(&k["id"]), s(&k["name"]), models, ai_store::utc_text(expires), state.into()]
                })
                .collect()
        })
        .unwrap_or_default();
    table(&["ID", "NAME", "MODELS", "EXPIRES (UTC)", "STATE"], &rows)
}

fn bytes_gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1e9)
}

fn probe_text(p: &MachineProfile, suggestions: &[OfferSuggestion]) -> String {
    let mut out = machine_text(p);
    out.push('\n');
    out.push_str(&suggestions_text(suggestions));
    out
}

fn machine_text(p: &MachineProfile) -> String {
    let mut rows = vec![
        vec!["os".to_string(), name(&p.os)],
        vec!["arch".into(), if p.arch.is_empty() { "-".into() } else { p.arch.clone() }],
        vec![
            "cpu".into(),
            format!("{} ({} cores, {} threads)", or_dash(&p.cpu.model), p.cpu.physical_cores, p.cpu.logical_cores),
        ],
        vec![
            "memory".into(),
            format!("{}{}", bytes_gb(p.memory_bytes), if p.unified_memory { ", unified" } else { "" }),
        ],
    ];
    if p.gpus.is_empty() {
        rows.push(vec!["gpu".into(), "none found".into()]);
    }
    for g in &p.gpus {
        rows.push(vec!["gpu".into(), format!("{} {} ({})", name(&g.vendor), g.name, bytes_gb(g.memory_bytes))]);
    }
    for d in &p.disks {
        rows.push(vec![
            "disk".into(),
            format!(
                "{}: {} free of {}{}",
                d.mount,
                bytes_gb(d.free_bytes),
                bytes_gb(d.total_bytes),
                if d.ephemeral { ", erased when the machine stops" } else { "" }
            ),
        ]);
    }
    let v = &p.virtualization;
    let virt: Vec<&str> = [(v.kvm, "KVM"), (v.apple_virtualization, "Apple Virtualization"), (v.hyper_v, "Hyper-V")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect();
    rows.push(vec!["virtualization".into(), if virt.is_empty() { "none".into() } else { virt.join(", ") }]);
    if let Some(c) = &p.cloud {
        rows.push(vec![
            "cloud".into(),
            format!(
                "{} {}{}",
                name(&c.provider),
                c.instance_type.clone().unwrap_or_default(),
                if c.charges_egress { ", charges for outbound traffic" } else { "" }
            ),
        ]);
    }
    if let Some(b) = p.on_battery {
        rows.push(vec!["power".into(), if b { "battery" } else { "mains" }.into()]);
    }
    table(&["MACHINE", ""], &rows)
}

fn suggestions_text(suggestions: &[OfferSuggestion]) -> String {
    let rows: Vec<Vec<String>> = suggestions
        .iter()
        .map(|sug| {
            vec![
                name(&sug.offer),
                if sug.suggested { "yes" } else { "no" }.into(),
                sug.reason.clone(),
                sug.limits.join("; "),
            ]
        })
        .collect();
    table(&["OFFER", "SUGGESTED", "REASON", "LIMITS"], &rows)
}

/// `offers`: what `probe` prints, as the service sees the machine, then
/// each offer's state and the guard's.
fn offers_text(v: &Value) -> Result<String, String> {
    let read = |what: &str| format!("the service's answer has no readable {what}");
    let machine: MachineProfile = serde_json::from_value(v["machine"].clone()).map_err(|_| read("machine"))?;
    let suggestions: Vec<OfferSuggestion> =
        serde_json::from_value(v["suggestions"].clone()).map_err(|_| read("suggestions"))?;
    let offers: Vec<OfferStatus> = serde_json::from_value(v["offers"].clone()).map_err(|_| read("offers"))?;
    let mut out = probe_text(&machine, &suggestions);
    out.push('\n');
    let rows: Vec<Vec<String>> = offers
        .iter()
        .map(|o| vec![name(&o.offer), o.state.as_str().to_string(), o.state.detail().unwrap_or("-").to_string()])
        .collect();
    out.push_str(&table(&["OFFER", "STATE", "DETAIL"], &rows));
    let g = &v["guard"];
    if g.is_object() {
        let polling = match g["polling"].as_str() {
            Some(_) if g["backingOff"] == json!(true) => {
                format!("backing off: {}", g["reason"].as_str().unwrap_or("pressure"))
            }
            Some(url) => format!("polling {url}, no pressure"),
            None => "no pressure signal polled".into(),
        };
        let priority = if g["lowPriority"] == json!(true) { "below normal priority" } else { "normal priority" };
        out.push_str(&format!("\nguard: {priority}; {polling}\n"));
    }
    Ok(out)
}

fn or_dash(s: &str) -> String {
    if s.is_empty() {
        "-".into()
    } else {
        s.to_string()
    }
}

/// The serde name of an ai-types enum, such as "internet-access", so the
/// table shows the same words as the API.
fn name<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => "-".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_types::{Gpu, GpuVendor, Offer};

    fn args(s: &str) -> Result<Args, String> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn commands_parse() {
        assert_eq!(args("status").unwrap().command, Command::Status);
        assert_eq!(args("--data /x models").unwrap(), Args { data: Some("/x".into()), command: Command::Models });
        assert_eq!(args("keys revoke 4").unwrap().command, Command::KeysRevoke { id: 4 });
        assert_eq!(
            args("keys create bot --models a,b --days 7 --origin http://127.0.0.1:3000").unwrap().command,
            Command::KeysCreate {
                name: "bot".into(),
                models: Some(vec!["a".into(), "b".into()]),
                days: Some(7),
                origins: vec!["http://127.0.0.1:3000".into()],
                mcp: false,
                metrics: false,
            }
        );
        assert_eq!(
            args("keys create claude --mcp --days 30").unwrap().command,
            Command::KeysCreate {
                name: "claude".into(),
                models: None,
                days: Some(30),
                origins: vec![],
                mcp: true,
                metrics: false
            }
        );
        assert_eq!(args("mcp").unwrap().command, Command::Mcp { url: None, key_file: None });
        assert_eq!(
            args("update check-disk-image /tmp/a.dmg").unwrap().command,
            Command::UpdateCheckDiskImage { file: "/tmp/a.dmg".into() }
        );
        #[cfg(not(target_os = "macos"))]
        assert!(update::check_disk_image(std::path::Path::new("a.dmg")).is_err());
        assert_eq!(
            args("mcp --key-file k.txt --url http://127.0.0.1:8000/mcp").unwrap().command,
            Command::Mcp { url: Some("http://127.0.0.1:8000/mcp".into()), key_file: Some("k.txt".into()) }
        );
        assert!(args("mcp --key 6529ai_x").is_err(), "the key never goes on the command line");
        // A key for metrics alone reaches no model unless --models names some.
        assert_eq!(
            args("keys create prometheus --metrics").unwrap().command,
            Command::KeysCreate {
                name: "prometheus".into(),
                models: Some(vec![]),
                days: None,
                origins: vec![],
                mcp: false,
                metrics: true
            }
        );
        assert_eq!(
            args("keys create both --models a --metrics").unwrap().command,
            Command::KeysCreate {
                name: "both".into(),
                models: Some(vec!["a".into()]),
                days: None,
                origins: vec![],
                mcp: false,
                metrics: true
            }
        );
        assert!(
            matches!(args("bench --tokens 64 --skip sessions").unwrap().command, Command::Bench(o) if o.tokens == 64)
        );
        assert_eq!(
            args("bench table a.json b.json").unwrap().command,
            Command::BenchTable { files: vec!["a.json".into(), "b.json".into()] }
        );
        assert!(args("bench table").is_err());
        assert!(args("bench --streams x").is_err());
        assert!(args("").is_err());
        assert!(args("keys revoke x").is_err());
        assert!(args("keys create bot --days").is_err());
        assert!(args("keys create bot --colour red").is_err());
        assert!(args("dance").is_err());
        assert_eq!(args("offers").unwrap().command, Command::Offers);
        assert_eq!(args("open").unwrap().command, Command::Open { print_only: false });
        assert_eq!(args("--data /x open --print").unwrap().command, Command::Open { print_only: true });
        assert!(args("open --browser firefox").is_err());
        assert_eq!(
            args("registry list --output image --not-served").unwrap().command,
            Command::RegistryList(registry::Filter { kind: None, output: Some("image".into()), served: Some(false) })
        );
        assert_eq!(args("registry fetch q").unwrap().command, Command::RegistryFetch { name: "q".into() });
        assert_eq!(
            args("registry serve q --off").unwrap().command,
            Command::RegistryServe { name: "q".into(), on: false, anyway: false }
        );
        assert_eq!(
            args("registry serve q --anyway").unwrap().command,
            Command::RegistryServe { name: "q".into(), on: true, anyway: true }
        );
        assert!(args("registry serve q --off --anyway").is_err());
        assert_eq!(
            args("registry build --tsv t --meta m --out o").unwrap().command,
            Command::RegistryBuild { tsv: "t".into(), meta: "m".into(), out: "o".into() }
        );
        assert!(args("registry build --tsv t").is_err());
        assert_eq!(
            args("gguf check m.gguf").unwrap().command,
            Command::GgufCheck { file: "m.gguf".into(), size: None }
        );
        assert_eq!(
            args("gguf check m.gguf --size 4096").unwrap().command,
            Command::GgufCheck { file: "m.gguf".into(), size: Some(4096) }
        );
        assert!(args("gguf check m.gguf --size big").unwrap_err().contains("not big"));
        assert!(args("gguf check").is_err());
        assert!(args("registry fetch").is_err());
        #[cfg(feature = "test-wallet")]
        assert_eq!(
            args("account link-test-wallet w.key").unwrap().command,
            Command::LinkTestWallet { secret: "w.key".into() }
        );
        assert!(args("account link-test-wallet").is_err());
        // Without the feature, as in every release package, the command
        // doesn't exist, so nobody is invited to put a wallet's secret in a
        // file.
        #[cfg(not(feature = "test-wallet"))]
        assert!(args("account link-test-wallet w.key").unwrap_err().contains("unknown command"));
        assert_eq!(args("network").unwrap().command, Command::Network);
        assert_eq!(args("chain").unwrap().command, Command::Chain);
        assert_eq!(args("chain providers").unwrap().command, Command::ChainProviders);
        assert_eq!(
            args("chain draft model --account 0xab --model m").unwrap().command,
            Command::ChainDraft { action: "model".into(), account: "0xab".into(), model: Some("m".into()) }
        );
        assert!(args("chain draft model --account 0xab").is_err(), "a model draft names its model");
        assert!(args("chain draft grant --account 0xab --model m").is_err());
        assert!(args("chain draft grant").is_err(), "no account");
        assert!(args("chain draft burn --account 0xab").is_err());
        assert_eq!(
            args("chain export grant --account 0xab --out g.json").unwrap().command,
            Command::ChainExport {
                action: "grant".into(),
                account: "0xab".into(),
                model: None,
                out: Some(PathBuf::from("g.json"))
            }
        );
        assert_eq!(
            args("chain export model --account 0xab --model m").unwrap().command,
            Command::ChainExport { action: "model".into(), account: "0xab".into(), model: Some("m".into()), out: None }
        );
        assert!(args("chain export model --account 0xab").is_err(), "a model export names its model");
        assert!(args("chain export open --account 0xab").is_err(), "only this computer's own records");
        assert!(args("chain export grant").is_err(), "no account");
        assert!(args("chain draft grant --account 0xab --out g.json").is_err(), "a draft prints its typed data");
        assert_eq!(args("chain wallet").unwrap().command, Command::ChainWallet);
        assert_eq!(
            args("chain wallet import key.txt").unwrap().command,
            Command::ChainWalletOpen { how: "import", secret: Some(PathBuf::from("key.txt")) }
        );
        assert_eq!(args("chain wallet provider --wait").unwrap().command, Command::ChainWalletProvider { wait: true });
        assert_eq!(
            args("chain wallet send transfer --to 0xab --amount 1.5").unwrap().command,
            Command::ChainWalletSend(SendArgs {
                action: "transfer".into(),
                to: Some("0xab".into()),
                amount: Some("1.5".into()),
                ..SendArgs::default()
            })
        );
        assert_eq!(
            args("chain wallet send open --to 0xab --amount 1 --days 3").unwrap().command,
            Command::ChainWalletSend(SendArgs {
                action: "open".into(),
                to: Some("0xab".into()),
                amount: Some("1".into()),
                days: Some(3),
                ..SendArgs::default()
            })
        );
        assert!(args("chain wallet send open --to 0xab --amount 1").is_ok(), "days are optional");
        assert_eq!(
            args("chain wallet send open --to 0xab --amount 0.1 --hours 1").unwrap().command,
            Command::ChainWalletSend(SendArgs {
                action: "open".into(),
                to: Some("0xab".into()),
                amount: Some("0.1".into()),
                hours: Some(1),
                ..SendArgs::default()
            })
        );
        assert!(args("chain wallet send collect").is_err(), "a collect names its channel");
        assert!(args("chain wallet send close --channel 0x1 --days 2").is_err());
        assert_eq!(args("chain channels").unwrap().command, Command::ChainChannels);
        assert!(args("chain wallet send transfer --to 0xab").is_err(), "no amount");
        assert!(args("chain wallet send claim --amount 1").is_err(), "only a transfer takes an amount");
        assert!(args("chain wallet send model").is_err(), "a model names its model");
        assert!(args("chain wallet send burn").is_err());
        assert_eq!(
            args("chain submit 0x1 0x2").unwrap().command,
            Command::ChainSubmit { tx_id: "0x1".into(), signature: "0x2".into() }
        );
        assert_eq!(args("service").unwrap().command, Command::Service { json: false });
        assert_eq!(args("--data /x service --json").unwrap().command, Command::Service { json: true });
        assert_eq!(args("stop").unwrap().command, Command::Stop);
        assert_eq!(args("start").unwrap().command, Command::Start);
        assert!(args("stop now").is_err());
        assert!(args("registry list --fast").is_err());
    }

    #[test]
    fn tables_line_up() {
        let t = table(&["A", "LONGER"], &[vec!["xyz".into(), "1".into()], vec!["q".into(), "22".into()]]);
        assert_eq!(t, "A    LONGER\nxyz  1\nq    22\n");
    }

    #[test]
    fn keys_show_their_state() {
        let v = json!({"data": [
            {"id": 1, "name": "a", "models": null, "expiresAt": 100, "revokedAt": null},
            {"id": 2, "name": "b", "models": ["m"], "expiresAt": 100, "revokedAt": 50},
            {"id": 3, "name": "c", "models": ["m", "n"], "expiresAt": 10, "revokedAt": null},
        ]});
        let t = keys_text(&v, 20);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[1].contains("all") && lines[1].ends_with("live"), "{t}");
        assert!(lines[2].ends_with("revoked"));
        assert!(lines[3].contains("m,n") && lines[3].ends_with("expired"));
    }

    #[test]
    fn models_and_status_render() {
        let m = json!({"data": [{"id": "q", "modality": "chat", "owned_by": "local", "state": "ready",
            "capabilities": ["vision"]}]});
        assert!(models_text(&m).lines().nth(1).unwrap().ends_with("vision"));
        let st = json!({"version": "0.1.0", "mode": "local", "pid": 7, "uptimeSeconds": 3720,
            "engines": [{"model": "q", "modality": "chat", "engine": "llama-cpp", "state": "ready", "restarts": 0,
            "detail": null}]});
        let t = status_text(&st);
        assert!(t.starts_with("6529-ai 0.1.0, local mode, pid 7, up 1 h 2 min"), "{t}");
        assert!(t.contains("llama-cpp"));
    }

    #[test]
    fn offers_print_the_machine_the_suggestions_and_each_state() {
        let mut p = MachineProfile::default();
        p.cpu.model = "Test CPU".into();
        let sugg: Vec<OfferSuggestion> = Offer::ALL
            .iter()
            .map(|&offer| OfferSuggestion {
                offer,
                suggested: offer == Offer::Ipfs,
                reason: "r".into(),
                limits: vec![],
            })
            .collect();
        let v = json!({
            "machine": p,
            "suggestions": sugg,
            "offers": [
                {"offer": "inference", "state": "running", "detail": "2 of 2 models ready"},
                {"offer": "vm", "state": "failed", "reason": "runsc not found at /usr/local/bin/runsc"},
                {"offer": "hosting", "state": "off"},
                {"offer": "ipfs", "state": "starting"},
                {"offer": "internet-access", "state": "running", "detail": "the recording proxy listens on 10.65.255.254:3128"},
            ],
            "guard": {"lowPriority": true, "polling": "http://127.0.0.1:8080/api/v1/pressure", "backingOff": false},
        });
        let t = offers_text(&v).unwrap();
        assert!(t.contains("Test CPU"), "{t}");
        assert!(t.lines().any(|l| l.starts_with("ipfs") && l.contains("yes")), "{t}");
        assert!(
            t.lines().any(|l| l.starts_with("vm ") && l.contains("failed") && l.contains("runsc not found")),
            "{t}"
        );
        assert!(t.lines().any(|l| l.starts_with("hosting") && l.contains("off")), "{t}");
        assert!(t.contains("guard: below normal priority; polling http://127.0.0.1:8080/api/v1/pressure"), "{t}");
        assert!(offers_text(&json!({"offers": []})).is_err());
    }

    #[test]
    fn probe_prints_the_machine_and_every_offer() {
        let mut p = MachineProfile::default();
        p.gpus.push(Gpu { vendor: GpuVendor::Nvidia, name: "H200".into(), memory_bytes: 141_000_000_000 });
        let sugg: Vec<OfferSuggestion> = Offer::ALL
            .iter()
            .map(|&offer| OfferSuggestion {
                offer,
                suggested: offer == Offer::Inference,
                reason: "r".into(),
                limits: vec![],
            })
            .collect();
        let t = probe_text(&p, &sugg);
        assert!(t.contains("nvidia H200 (141.0 GB)"), "{t}");
        assert!(t.contains("internet-access"));
        assert!(t.lines().any(|l| l.starts_with("inference") && l.contains("yes")));
    }
}
