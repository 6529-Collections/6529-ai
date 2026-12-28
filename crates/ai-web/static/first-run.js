// @ts-check
// Words and choices for a first run: what this computer can run, or why its
// processor can run no model, the short list of registry models that fit,
// the Start section's answer, the three ways to take part in the network,
// what each offer does for others, and the territory. No DOM, so Node
// tests it.

import { tr } from "./language.js";
import { andList, formatBytes, gpuText, sentence } from "./format.js";

/**
 * @typedef {import("./api-types").MachineProfile} MachineProfile
 * @typedef {import("./api-types").ModelBudget} ModelBudget
 * @typedef {import("./api-types").RegistryModelReply} RegistryModelReply
 * @typedef {import("./api-types").NetworkChoiceView} NetworkChoiceView
 * @typedef {import("./api-types").Offer} Offer
 */

/**
 * How big a model this computer can run, in the page's words. The figures
 * come from the service (`modelBudget` in GET /ai/v1/offers, from
 * `ModelBudget` in ai-types), which checks the same budget before it
 * starts a served model, so the page and the service can't disagree.
 * `bytes` is what the models served at once may take together; `suggest`
 * is the largest the short list suggests, smaller on the CPU, where a big
 * model runs too slowly to be worth it. An estimate; the engine has the
 * last word.
 * @param {MachineProfile} m
 * @param {ModelBudget | null} b Null when the probe read no memory.
 * @returns {{ bytes: number, suggest: number, gpu: boolean, words: string }}
 */
export function fitBudget(m, b) {
  if (!b) return { bytes: Infinity, suggest: Infinity, gpu: false, words: tr("This computer's memory couldn't be read, so no model is marked too big.") };
  if (b.runs_on === "gpu") {
    const discrete = m.gpus.filter((g) => (g.vendor === "nvidia" || g.vendor === "amd") && g.memory_bytes > 0);
    const largest = discrete.reduce((a, g) => (g.memory_bytes > a.memory_bytes ? g : a), discrete[0]);
    const more = discrete.length > 1 ? tr` and ${discrete.length - 1} more` : "";
    const gpu = largest ? `${gpuText(largest)}${more}` : "GPU";
    return { bytes: b.bytes, suggest: b.suggest_bytes, gpu: true, words: tr`${gpu}: models up to about ${formatBytes(b.bytes)}.` };
  }
  if (b.runs_on === "shared") {
    return { bytes: b.bytes, suggest: b.suggest_bytes, gpu: true, words: tr`${formatBytes(m.memory_bytes)} shared with the GPU: models up to about ${formatBytes(b.bytes)}.` };
  }
  return { bytes: b.bytes, suggest: b.suggest_bytes, gpu: false, words: tr`No GPU: models up to about ${formatBytes(b.suggest_bytes)} run on the CPU, slowly.` };
}

/**
 * Why this computer's processor can't run models, as Start says it, or
 * null when it can, or when the probe couldn't tell. The engines are built
 * for ARMv8.2 with dot products and half floats, and for x86-64 with AVX2;
 * the probe lists the instructions this processor lacks, and the service
 * then starts no engine.
 * @param {MachineProfile} m
 */
export function cantRunWords(m) {
  const lacks = m.cpu.missing_features || [];
  if (!lacks.length) return null;
  if (m.arch === "aarch64") {
    return tr("This processor can't run models: 6529 AI's engines need an ARM processor with dot-product instructions (ARMv8.2), such as a Raspberry Pi 5. A Raspberry Pi 4 is ARMv8.0.");
  }
  if (m.arch === "x86_64") {
    return tr("This processor can't run models: 6529 AI's engines need an x86-64 processor with AVX2 instructions, such as an Intel Core from 2013 on or an AMD Ryzen.");
  }
  return tr`This processor can't run models: it lacks ${andList(lacks)}, which 6529 AI's engines need.`;
}

/**
 * Behind Start's How?: what the processor lacks, by the names Linux gives
 * the instructions, and what still works. Null when it lacks nothing.
 * @param {MachineProfile} m
 */
export function lacksWords(m) {
  const lacks = m.cpu.missing_features || [];
  return lacks.length ? tr`This processor lacks ${andList(lacks)}. Models from other companies and IPFS need no engine, and work here.` : null;
}

/** Names whose publisher removed the model's refusals. */
const REFUSALS_REMOVED = /abliterated|uncensored|heretic/i;
/** Names of models made for one task, such as reading documents. */
const ONE_TASK = /ocr|math|coder|code|asr|tts|extract|translat|-mt\d|sec-|deephat|guard|embed|rerank|docling|parse|robo/i;

/**
 * Whether a registry model chats: it reads and makes text, and this
 * install can serve it.
 * @param {RegistryModelReply} m
 */
export function servesChat(m) {
  return m.kind === "model" && !!m.engine && !m.cannotServe && m.inputs.includes("text") && m.outputs.includes("text");
}

/**
 * One model in two registry entries, the first kept in the short list
 * where both can be served, the second left out: the one that answered
 * one chat faster on an Apple M1 (docs/benchmarks.md). Only a Mac serves
 * an MLX entry, so elsewhere the other entry shows alone.
 */
export const TWINS = [["qwen3-4b-gguf", "qwen3-4b-mlx-4bit"]];

/**
 * The Start section's short list: the chat models served here or on disk
 * first, then the general chat models that fit, biggest first. It leaves
 * out models made for one task, models whose refusals were removed, and
 * the slower of TWINS when both serve here; Models lists every one.
 * @param {RegistryModelReply[]} models
 * @param {number} budget Bytes, from fitBudget.
 * @param {number} [most]
 */
export function startModels(models, budget, most = 5) {
  const here = models.filter((m) => servesChat(m) && (m.served || m.onDisk || (m.fetch && m.fetch.state === "fetching")));
  const serves = (/** @type {string} */ name) => models.some((m) => m.name === name && servesChat(m));
  const slower = new Set(TWINS.filter(([kept, other]) => serves(kept) && serves(other)).map(([, other]) => other));
  const fits = models
    .filter((m) => servesChat(m) && !here.includes(m) && !slower.has(m.name) && m.totalBytes <= budget && !REFUSALS_REMOVED.test(m.name) && !ONE_TASK.test(m.name))
    .sort((a, b) => b.totalBytes - a.totalBytes || a.name.localeCompare(b.name));
  return [...here, ...fits].slice(0, Math.max(most, here.length));
}

/**
 * A row's words for a model too big for this computer's estimate, or null.
 * @param {RegistryModelReply} m
 * @param {number} budget
 */
export function tooBig(m, budget) {
  if (m.notStarted) return null;
  return m.totalBytes > budget ? tr`Bigger than this computer's estimate of ${formatBytes(budget)}.` : null;
}

/**
 * A row's words for a served model the service didn't start because it
 * doesn't fit this computer's memory: the service's reason, then what to
 * do. Stopping another model helps only when the reason names others:
 * not for files bigger than the estimate, nor for a model whose working
 * memory alone ("with its working memory it needs ...") passes the room.
 * Null for any other model.
 * @param {RegistryModelReply} m
 * @param {number} budget
 */
export function notStartedWords(m, budget) {
  if (!m.notStarted) return null;
  const alone = m.totalBytes > budget || m.notStarted.startsWith("with its working memory");
  const next = alone ? tr("Choose a smaller model, or start it anyway.") : tr("Stop another model, or start it anyway.");
  return `${sentence(m.notStarted)} ${next}`;
}

/**
 * What the page asks before it serves a model that doesn't fit, in place,
 * with the safe choice first.
 */
export const SERVE_ANYWAY = {
  /** @param {string} name */
  question: (name) => tr`Serve ${name} anyway?`,
  words: tr("This model needs more memory than this computer gives models. It may slow the computer down or freeze it."),
  keep: tr("Cancel"),
  go: tr("Serve anyway"),
};

/**
 * Whether an error from POST /ai/v1/registry/{name}/serve is its refusal
 * of a model that doesn't fit, which the page turns into SERVE_ANYWAY's
 * question. `cannot_serve`, a model that can never run here, is not.
 * @param {unknown} err
 */
export function doesNotFit(err) {
  return !!err && typeof err === "object" && /** @type {{ code?: unknown }} */ (err).code === "does_not_fit";
}

/**
 * A row's words for a model that fits alone but not beside the models
 * already served here, or null. Each served model's engine holds the
 * whole model in memory, so the models served at once must fit the
 * estimate together; past it, an engine can't load and keeps restarting.
 * A served model whose download or engine failed holds nothing and isn't
 * counted, nor is one the service didn't start, whose row says why.
 * @param {RegistryModelReply} m
 * @param {RegistryModelReply[]} models Every model in the list.
 * @param {number} budget
 */
export function tooBigBeside(m, models, budget) {
  if (m.totalBytes > budget || m.notStarted) return null;
  const others = models.filter((o) => o.name !== m.name && o.served && !o.notStarted && o.engineState !== "failed" && !(o.fetch && o.fetch.state === "failed"));
  const total = others.reduce((sum, o) => sum + o.totalBytes, m.totalBytes);
  if (!others.length || total <= budget) return null;
  const names = others.map((o) => o.name);
  const list = names.length === 1 ? names[0] : tr`${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
  const sum = formatBytes(total);
  const estimate = tr`more than this computer's estimate of ${formatBytes(budget)}`;
  return m.served
    ? tr`It and ${list} need about ${sum} together, ${estimate}, so its engine may not start. Stop serving one of them.`
    : tr`Served beside ${list}, it would need about ${sum}, ${estimate}. Stop serving ${names.length === 1 ? list : tr("one of them")} first.`;
}

/**
 * A registry model's license in a row: its SPDX name when known, else its
 * class.
 * @param {RegistryModelReply} m
 * @param {string | null} [spdx]
 */
export function licenseWords(m, spdx = null) {
  const kind = m.licenseClass === "permissive" ? tr("permissive license") : m.licenseClass === "conditional" ? tr("license with conditions") : tr`${m.licenseClass} license`;
  return spdx ? `${spdx}, ${kind}` : kind;
}

/**
 * How the network stands for the Start section's answer.
 * @typedef {{ use: boolean, serve: boolean, models: number, waiting?: boolean, on?: boolean }} NetworkPart
 *   `waiting`: it serves nobody until the account is linked; `on`: the
 *   network offers this computer's models now.
 */

/**
 * The Start section's answer: what runs here, and the next step. On a
 * processor that can't run models, models from other providers or
 * companies are the next step; `companies` asks for the button to them.
 * @param {RegistryModelReply[]} shown The short list.
 * @param {NetworkPart | null} net Null when the page can't read it.
 * @param {boolean} [network] Whether the page shows the network; false
 *   when the config's `[network] show_in_page` hides it, and the answer
 *   then speaks of this computer alone.
 * @param {boolean} [runs] Whether this processor can run models; false
 *   when `cantRunWords` gives a reason.
 * @returns {{ headline: string, lede: string, chat: boolean, companies?: boolean }}
 */
export function startAnswer(shown, net, network = true, runs = true) {
  const served = shown.filter((m) => m.served);
  /** @param {RegistryModelReply} m */
  const broken = (m) => m.engineState === "failed" || m.engineState === "unhealthy" || (!!m.fetch && m.fetch.state === "failed");
  const ready = served.find((m) => m.engineState === "ready");
  const failed = served.find(broken);
  const held = served.find((m) => !!m.notStarted);
  const getting = served.find((m) => m.engineState !== "ready" && !broken(m) && !m.notStarted);
  if (ready) {
    if (!network) return { headline: tr`${ready.name} is ready.`, lede: tr("Chat with it now."), chat: true };
    const next = !net || !net.serve ? tr("To offer it to others, choose Serve below.")
      : net.waiting ? tr("Link your 6529 account below so others can use it.")
        : net.on ? tr("Others on the network can use it too.") : tr("The network offers it to others at its next check.");
    return { headline: tr`${ready.name} is ready.`, lede: tr`Chat with it now. ${next}`, chat: true };
  }
  if (!runs) {
    if (network && net && net.use && net.models) {
      return { headline: tr("Chat uses models from other providers."), lede: tr("Pick one in Chat: its name ends in (on another computer)."), chat: true };
    }
    const lede = network ? tr("Use models from other providers below, or a company's models with your own key.") : tr("Models from other companies still work here, with your own key.");
    return { headline: tr("This processor can't run models."), lede, chat: false, companies: true };
  }
  if (getting) {
    const f = getting.fetch;
    const lede = f && f.state === "fetching" && f.totalBytes
      ? tr`Downloading: ${formatBytes(f.doneBytes)} of ${formatBytes(f.totalBytes)}. Chat can use it once it starts.`
      : tr("Its files are checked, then its engine starts. Chat can use it then.");
    return { headline: tr`${getting.name} is getting ready.`, lede, chat: false };
  }
  if (held) {
    return { headline: tr`${held.name} isn't started.`, lede: tr("It needs more memory than this computer gives models. Its row below says what to do."), chat: false };
  }
  if (failed) {
    const lede = failed.fetch && failed.fetch.state === "failed"
      ? tr("Its files didn't download. Its row below says why. Try again, or choose another model.")
      : tr("Its engine stopped. Its row below says why. Try again, or choose another model.");
    return { headline: tr`${failed.name} didn't start.`, lede, chat: false };
  }
  if (!network) return { headline: tr("Choose a model to run here."), lede: tr("Its files download once, then it runs on this computer."), chat: false };
  if (net && net.use) {
    return net.models
      ? { headline: tr("Chat uses models from other providers."), lede: tr("Pick one in Chat: its name ends in (on another computer). You can also run one here."), chat: true }
      : { headline: tr("No provider offers a model yet."), lede: tr("This computer is on the network and waits for one. You can run a model here meanwhile."), chat: false };
  }
  return { headline: tr("Choose how this computer gets models."), lede: tr("Run one here, or use the ones other providers serve. Nothing goes on the network until you choose."), chat: false };
}

/**
 * The Provider sections that exist only for the network: its own, and
 * the offers of other providers. The page leaves them out while it hides
 * the network.
 */
export const NETWORK_SECTIONS = ["network", "remote", "champions"];

/**
 * The Provider sections the page shows.
 * @template {{ id: string }} S
 * @param {S[]} sections
 * @param {boolean} network Whether the page shows the network.
 * @returns {S[]}
 */
export function pageSections(sections, network) {
  return network ? sections : sections.filter((s) => !NETWORK_SECTIONS.includes(s.id));
}

/**
 * Chat's next step when no chat model runs yet, for the owner.
 * @param {boolean} network Whether the page shows the network.
 */
export function noChatModelWords(network) {
  return network ? tr("Run one on this computer, or use models other providers serve.") : tr("Run one on this computer.");
}

/** The three ways to take part in the network, in the order shown. */
export const NETWORK_WAYS = /** @type {const} */ (["off", "use", "serve"]);

/** @typedef {typeof NETWORK_WAYS[number]} NetworkWay */

/**
 * The way a choice makes.
 * @param {{ use: boolean, serve: boolean }} c
 * @returns {NetworkWay}
 */
export function wayOf(c) {
  return c.serve ? "serve" : c.use ? "use" : "off";
}

/**
 * The body of POST /ai/v1/network for a way.
 * @param {NetworkWay} way
 * @returns {import("./api-types").NetworkChoice}
 */
export function networkBody(way) {
  return { use: way !== "off", serve: way === "serve" };
}

/** Each way's title and its sentence, as the radios show them. @type {Record<NetworkWay, [string, string]>} */
export const WAY_WORDS = {
  off: [tr("Only this computer"), tr("Nothing goes on the network. Chat uses the models served here.")],
  use: [tr("Use models from other providers"), tr("Your prompts go to the provider that serves the model you pick.")],
  serve: [tr("Use them, and serve to others"), tr("Others' prompts also run on the models served here.")],
};

/**
 * What changes when the person picks `next` over `now`, said before it
 * happens: null when nothing new goes on the network. On `tor` peers see
 * an onion address; on `direct` and `both` they see the IP address.
 * @param {NetworkWay} now
 * @param {NetworkWay} next
 * @param {string} transport `tor`, `direct` or `both`, from `[network]`
 * @returns {string | null}
 */
export function wayWarning(now, next, transport) {
  if (next === "off" || next === now) return null;
  if (transport === "tor") {
    if (next === "use") return now === "serve" ? null : tr("Connections go through Tor: the providers you use see a Tor relay's address, never this computer's. The provider you use reads your prompts.");
    return tr("Connections go through Tor. Serving gives every peer this computer's onion address, never its IP address, and lets them connect to it through Tor. You read the prompts you serve.");
  }
  const direct = tr("Connections are direct: every computer this one connects to sees its IP address, at home your home's address.");
  if (next === "use") return now === "serve" ? null : tr`${direct} The provider you use reads your prompts.`;
  return tr`${direct} Serving also lists that address for every peer, and lets them connect to this computer.`;
}

/**
 * How the network stands, as Start's row shows it: a mark and a sentence.
 * @param {NetworkChoiceView} c
 * @param {{ peers: number, providers: number, waiting: string | null } | null} seen Null while no network runs;
 *   `providers` counts the listed providers reached, and `waiting` is the
 *   service's reason while serving waits.
 * @returns {{ tone: "ok" | "wait" | "off" | "bad", word: string, words: string }}
 */
export function networkRow(c, seen) {
  if (c.failed && !seen) return { tone: "bad", word: tr("Failed"), words: sentence(c.failed) };
  if (!c.use) return { tone: "off", word: tr("Off"), words: tr("Nothing goes on the network.") };
  if (!seen) return { tone: "wait", word: tr("Starting"), words: tr("The service starts it at once; read again in a moment.") };
  if (c.serve && seen.waiting !== null) {
    const words = accountWaits(seen.waiting) ? tr("It serves nobody until your 6529 account is linked, below.") : sentence(seen.waiting || tr("It can't serve yet"));
    return { tone: "wait", word: tr("Waiting"), words };
  }
  const listed = c.list.length;
  if (!listed && !c.serve) return { tone: "wait", word: tr("On"), words: tr("No provider is listed yet; add one under Network.") };
  if (!seen.peers) return { tone: "wait", word: tr("On"), words: tr("No peer is connected yet.") };
  const words = seen.providers ? tr("Other providers are in reach.") : listed ? tr("No listed provider has answered yet.") : tr("Computers that list this one can reach it.");
  return { tone: "ok", word: c.serve ? tr("Serving") : tr("On"), words };
}

/**
 * Whether serving waits for the account's signature, from the service's
 * reason.
 * @param {string | null} why
 */
export function accountWaits(why) {
  return !!why && /authorization/i.test(why);
}

/**
 * What an offer does, said in its row: for others while this computer
 * serves on the network, else for this computer alone.
 * @param {Offer} offer
 * @param {boolean} serving
 */
export function offerMeaning(offer, serving) {
  /** @type {Record<Offer, [string, string]>} */
  const words = {
    inference: [tr("Runs the models you serve, for this computer."), tr("Others' requests run on the models you serve.")],
    vm: [tr("Your agents run work sessions here, in a VM."), tr("Others' agents run work sessions on this computer.")],
    hosting: [tr("Your agents host their apps here."), tr("Others' agents host their apps on this computer.")],
    ipfs: [tr("Keeps the models you download in IPFS and shares them with others."), tr("Kubo keeps files here, and others check that it does.")],
    "internet-access": [tr("Sessions here reach the internet through a recording proxy."), tr("Others' sessions reach the internet from your address.")],
  };
  return words[offer][serving ? 1 : 0];
}

/**
 * The countries typed into the territory box: split at commas and spaces,
 * in capitals. The API checks each code.
 * @param {string} text
 */
export function parseTerritory(text) {
  return [...new Set(String(text).split(/[\s,;]+/).map((c) => c.trim().toUpperCase()).filter(Boolean))];
}

/**
 * The territory row's words.
 * @param {string[]} codes
 */
export function territoryWords(codes) {
  return codes.length ? `${andList(codes)}.` : tr("None stated, so licenses that exclude countries only warn.");
}
