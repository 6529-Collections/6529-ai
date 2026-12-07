// @ts-check
// Tests for a first run's words and choices (first-run.js): what this
// computer can run, or why its processor can't, the Start section's short
// list and answer, the
// network's three ways and their warnings, each offer's meaning, the
// territory, and which models the pickers show (models.js). Node only, no
// packages:
//
//     node --test "crates/ai-web/js-tests/*.test.js"

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import {
  NETWORK_SECTIONS, SERVE_ANYWAY, cantRunWords, doesNotFit, fitBudget, lacksWords, licenseWords, networkBody, networkRow, noChatModelWords, notStartedWords, offerMeaning,
  pageSections, parseTerritory, servesChat, startAnswer, startModels, territoryWords, tooBig, tooBigBeside, TWINS, wayOf, wayWarning,
} from "../static/first-run.js";
import { registryWhat } from "../static/format.js";
import { usable } from "../static/models.js";

/**
 * @typedef {import("../static/api-types").MachineProfile} MachineProfile
 * @typedef {import("../static/api-types").ModelBudget} ModelBudget
 * @typedef {import("../static/api-types").RegistryModelReply} RegistryModelReply
 * @typedef {import("../static/api-types").NetworkChoiceView} NetworkChoiceView
 */

/**
 * @param {Partial<MachineProfile>} [over]
 * @returns {MachineProfile}
 */
function machine(over = {}) {
  return {
    os: "windows",
    arch: "x86_64",
    cpu: { model: "Test CPU", physical_cores: 8, logical_cores: 16, missing_features: [] },
    memory_bytes: 32e9,
    unified_memory: false,
    gpus: [],
    disks: [],
    virtualization: { kvm: false, apple_virtualization: false, hyper_v: false, hypervisor_platform: false },
    cloud: null,
    on_battery: null,
    public_address: null,
    ...over,
  };
}

/**
 * @param {Partial<RegistryModelReply>} [over]
 * @returns {RegistryModelReply}
 */
function model(over = {}) {
  return {
    name: "m",
    kind: "model",
    inputs: ["text"],
    outputs: ["text"],
    engines: ["llama.cpp"],
    licenseClass: "permissive",
    conditions: 1,
    totalBytes: 2.5e9,
    filesCid: "bafy",
    manifestCid: "bafk",
    served: false,
    engineState: null,
    engineDetail: null,
    engineSince: null,
    engineFault: null,
    onDisk: false,
    fetch: null,
    territory: null,
    engine: "llama.cpp",
    cannotServe: null,
    notStarted: null,
    ...over,
  };
}

/**
 * The budget the service sends in GET /ai/v1/offers. The figures in these
 * tests are what `MachineProfile::model_budget` in ai-types gives for the
 * same machines; its own tests check them. The page doesn't read
 * `room_bytes`, the fit check's limit with working memory: here the
 * memory the 85% share or the CPU's half came from, near enough.
 * @param {number} bytes
 * @param {"gpu" | "shared" | "cpu"} on
 * @param {number} [suggest]
 * @returns {ModelBudget}
 */
function budgetOf(bytes, on, suggest = bytes) {
  const room = on === "cpu" ? bytes * 1.5 : Math.round(bytes / 0.85);
  return { bytes, suggest_bytes: suggest, room_bytes: room, runs_on: on };
}

/**
 * A Mac of `gib` GiB, its GPU's share as the probe gives it.
 * @param {number} gib
 * @param {number} share
 */
const macOf = (gib, share) => machine({ os: "macos", arch: "aarch64", unified_memory: true, memory_bytes: gib * 2 ** 30, gpus: [{ vendor: "apple", name: "Apple M2", memory_bytes: share }] });

test("what this computer can run comes from the service's budget, in words for its GPUs, its shared memory or its CPU", () => {
  const gpu = fitBudget(machine({ gpus: [{ vendor: "nvidia", name: "GeForce RTX 4090", memory_bytes: 24e9 }] }), budgetOf(20.4e9, "gpu"));
  assert.deepEqual([gpu.bytes, gpu.suggest, gpu.gpu], [20.4e9, 20.4e9, true]);
  assert.equal(gpu.words, "NVIDIA GeForce RTX 4090, 24.0 GB: models up to about 20.4 GB.");
  const two = fitBudget(machine({ gpus: [{ vendor: "nvidia", name: "H100", memory_bytes: 80e9 }, { vendor: "nvidia", name: "H100", memory_bytes: 80e9 }] }), budgetOf(136e9, "gpu"));
  assert.match(two.words, /^NVIDIA H100, 80\.0 GB and 1 more: models up to about 136 GB\.$/);
  // An 8 GB Mac: macOS and the browser keep 5 GiB, so models up to about
  // 2.7 GB, not the 4.8 GB the GPU's share alone would give.
  const air = fitBudget(macOf(8, 5_726_633_984), budgetOf(2_738_041_590, "shared"));
  assert.equal(air.words, "8.6 GB shared with the GPU: models up to about 2.7 GB.");
  assert.equal(air.bytes, 2_738_041_590);
  // Without a GPU, models may take half the memory, and the short list
  // suggests up to 5.5 GB, since a big model runs slowly on the CPU.
  const cpu = fitBudget(machine(), budgetOf(16e9, "cpu", 5.5e9));
  assert.deepEqual([cpu.bytes, cpu.suggest, cpu.gpu], [16e9, 5.5e9, false]);
  assert.equal(cpu.words, "No GPU: models up to about 5.5 GB run on the CPU, slowly.");
  // A probe that read no memory: nothing is marked, and the service
  // checks nothing either.
  const unknown = fitBudget(machine({ memory_bytes: 0 }), null);
  assert.equal(unknown.bytes, Infinity);
  assert.equal(unknown.words, "This computer's memory couldn't be read, so no model is marked too big.");
});

test("the short list holds chat models this install runs and that fit, biggest first", () => {
  const list = [
    model({ name: "small", totalBytes: 1e9 }),
    model({ name: "big", totalBytes: 9e9 }),
    model({ name: "fits", totalBytes: 5e9 }),
    model({ name: "olmocr-2-7b", totalBytes: 4e9 }),
    model({ name: "qwen3.5-9b-uncensored-aggressive-q4_k_m", totalBytes: 4.5e9 }),
    model({ name: "torch", engines: ["pytorch"], engine: null, cannotServe: "it runs on pytorch, which this service doesn't run" }),
    model({ name: "embed", outputs: ["embedding"] }),
    model({ name: "picture", outputs: ["image"], engine: "stable-diffusion.cpp" }),
  ];
  assert.deepEqual(startModels(list, 5.5e9).map((m) => m.name), ["fits", "small"]);
  // A model served here, or downloading, comes first whatever its size.
  const served = [...list, model({ name: "mine", totalBytes: 30e9, served: true })];
  assert.deepEqual(startModels(served, 5.5e9).map((m) => m.name), ["mine", "fits", "small"]);
  const many = Array.from({ length: 9 }, (_, i) => model({ name: `m${i}`, totalBytes: (i + 1) * 1e8 }));
  assert.equal(startModels(many, 5e9).length, 5);
  // On a Mac both builds of Qwen3-4B serve, and the short list keeps the
  // one TWINS names first; elsewhere the MLX build can't be served.
  const [kept, other] = TWINS[0];
  const twins = [model({ name: kept, totalBytes: 2.5e9 }), model({ name: other, totalBytes: 2.2e9 })];
  assert.deepEqual(startModels(twins, 5.5e9).map((m) => m.name), [kept]);
  const off = [twins[0], model({ name: other, totalBytes: 2.2e9, cannotServe: "its engine, MLX, runs on a Mac" })];
  assert.deepEqual(startModels(off, 5.5e9).map((m) => m.name), [kept]);
  const alone = [model({ name: other, totalBytes: 2.2e9 })];
  assert.deepEqual(startModels(alone, 5.5e9).map((m) => m.name), [other], "alone, the other shows");
  // Served or on disk, it shows whatever TWINS says.
  const onDisk = [twins[0], model({ name: other, totalBytes: 2.2e9, onDisk: true })];
  assert.deepEqual(startModels(onDisk, 5.5e9).map((m) => m.name), [other, kept]);
  assert.equal(servesChat(model({ cannotServe: "this install has no llama.cpp program; it needs [engines] llama_server in the config" })), false);
  assert.equal(tooBig(model({ totalBytes: 9e9 }), 5.5e9), "Bigger than this computer's estimate of 5.5 GB.");
  assert.equal(tooBig(model({ totalBytes: 1e9 }), 5.5e9), null);
  assert.equal(licenseWords(model(), "Apache-2.0"), "Apache-2.0, permissive license");
  assert.equal(licenseWords(model({ licenseClass: "conditional" })), "license with conditions");
});

test("models served together must fit together", () => {
  // A tester's Mac, 51.5 GB shared with the GPU, served qwen3.8-27b and
  // then nemotron-3-nano-omni-30b: each fits alone, both don't, and the
  // second engine kept restarting with nothing on the page to say why.
  const budget = 32.9e9;
  const qwen = model({ name: "qwen3.8-27b", totalBytes: 29.5e9, served: true, engineState: "ready" });
  const nemotron = model({ name: "nemotron-3-nano-omni-30b", totalBytes: 25.4e9 });
  assert.equal(tooBigBeside(nemotron, [qwen, nemotron], budget),
    "Served beside qwen3.8-27b, it would need about 54.9 GB, more than this computer's estimate of 32.9 GB. Stop serving qwen3.8-27b first.");
  // Once both are served, each row says so.
  const both = model({ ...nemotron, served: true, engineState: "starting" });
  assert.equal(tooBigBeside(both, [qwen, both], budget),
    "It and qwen3.8-27b need about 54.9 GB together, more than this computer's estimate of 32.9 GB, so its engine may not start. Stop serving one of them.");
  assert.equal(tooBigBeside(qwen, [qwen, both], budget),
    "It and nemotron-3-nano-omni-30b need about 54.9 GB together, more than this computer's estimate of 32.9 GB, so its engine may not start. Stop serving one of them.");
  // Two others: named both, and "one of them".
  const small = model({ name: "small", totalBytes: 3e9, served: true, engineState: "ready" });
  assert.equal(tooBigBeside(nemotron, [qwen, small, nemotron], budget),
    "Served beside qwen3.8-27b and small, it would need about 57.9 GB, more than this computer's estimate of 32.9 GB. Stop serving one of them first.");
  // What fits together, a model alone, one too big alone (tooBig says
  // that), and served models that hold nothing say nothing.
  assert.equal(tooBigBeside(model({ name: "tiny", totalBytes: 2e9 }), [qwen], budget), null);
  assert.equal(tooBigBeside(nemotron, [nemotron], budget), null);
  assert.equal(tooBigBeside(model({ name: "huge", totalBytes: 40e9 }), [qwen], budget), null);
  const failed = model({ name: "failed", totalBytes: 29.5e9, served: true, engineState: "failed" });
  const notFetched = model({ name: "not-fetched", totalBytes: 29.5e9, served: true, fetch: { state: "failed", file: null, doneBytes: 0, totalBytes: 29.5e9, via: "gateway", detail: "HTTP 404", pinned: false } });
  assert.equal(tooBigBeside(nemotron, [failed, notFetched, nemotron], budget), null);
  assert.equal(tooBigBeside(nemotron, [model({ name: "on-disk", totalBytes: 29.5e9, onDisk: true }), nemotron], budget), null, "a model on disk but not served holds no memory");
});

// A tester's Mac answered HTTP 500 for every ERNIE-Image-Turbo image: its
// GPU ran out of memory. The GPU's share below is what the probe gives
// (metal_working_set in ai-probe): two thirds of the memory on a Mac of
// 32 GB or less, three quarters above. The probe gave every Mac three
// quarters before.
test("on Macs of 24, 32 and 36 GB the image models' estimate follows the GPU's share", () => {
  /**
   * @param {number} gib
   * @param {number} gpu
   */
  const mac = (gib, gpu) => fitBudget(macOf(gib, gpu), budgetOf(Math.floor(Math.min(gpu, gib * 2 ** 30 - 5 * 2 ** 30) / 100) * 85, "shared"));
  const ernie = model({ name: "ernie-image-turbo", outputs: ["image"], engines: ["stable-diffusion.cpp"], engine: "stable-diffusion.cpp", totalBytes: 24_120_887_913 });
  const mac24 = mac(24, 17_179_869_184);
  assert.equal(mac24.words, "25.8 GB shared with the GPU: models up to about 14.6 GB.");
  assert.equal(tooBig(ernie, mac24.bytes), "Bigger than this computer's estimate of 14.6 GB.");
  const mac32 = mac(32, 22_906_503_168);
  assert.equal(mac32.words, "34.4 GB shared with the GPU: models up to about 19.5 GB.");
  assert.equal(tooBig(ernie, mac32.bytes), "Bigger than this computer's estimate of 19.5 GB.");
  const mac36 = mac(36, 28_991_029_248);
  assert.equal(mac36.words, "38.7 GB shared with the GPU: models up to about 24.6 GB.");
  assert.equal(tooBig(ernie, mac36.bytes), null, "it fits alone, with 4.9 GB of the GPU's share for its work");
  // Beside a chat model, the GPU's share runs out.
  const chat = model({ name: "qwen3-4b-gguf", totalBytes: 2.5e9, served: true, engineState: "ready" });
  assert.equal(tooBigBeside(ernie, [chat, ernie], mac36.bytes),
    "Served beside qwen3-4b-gguf, it would need about 26.6 GB, more than this computer's estimate of 24.6 GB. Stop serving qwen3-4b-gguf first.");
  // The old three quarters let 16 GB image models onto a 24 GB Mac, where
  // their files alone fill 94% of the GPU's 17.2 GB.
  const flux = model({ name: "flux2-klein-4b", outputs: ["image"], engines: ["stable-diffusion.cpp"], engine: "stable-diffusion.cpp", totalBytes: 16_132_308_636 });
  assert.equal(tooBig(flux, mac(24, 24 * 2 ** 30 * 0.75).bytes), null, "the old share");
  assert.equal(tooBig(flux, mac24.bytes), "Bigger than this computer's estimate of 14.6 GB.");
  const zImage = model({ name: "z-image-turbo", outputs: ["image"], engines: ["stable-diffusion.cpp"], engine: "stable-diffusion.cpp", totalBytes: 20_690_152_836 });
  assert.equal(tooBig(zImage, mac(32, 32 * 2 ** 30 * 0.75).bytes), null, "the old share on 32 GB");
  assert.notEqual(tooBig(zImage, mac32.bytes), null);
});

// A tester's 8 GB MacBook Air froze at every start once a reinstall kept
// a model too big for it in served.json. The service now leaves such a
// model served but not started, and the page says why and what to do.
test("a served model the service didn't start says why, what to do, and counts for nothing", () => {
  const air = 2_738_041_590;
  const big = model({ name: "qwen3.5-9b", totalBytes: 6_602_239_032, served: true, onDisk: true, notStarted: "it needs about 6.6 GB, and this Mac gives models about 2.7 GB" });
  assert.equal(notStartedWords(big, air), "It needs about 6.6 GB, and this Mac gives models about 2.7 GB. Choose a smaller model, or start it anyway.");
  // One that fits alone but not beside the models started before it.
  const beside = model({ name: "qwen3.5-4b", totalBytes: 5_157_984_376, served: true, notStarted: "it and gemma-4-e2b need about 11.1 GB together, and this Mac gives models about 9.7 GB" });
  assert.equal(notStartedWords(beside, 9_735_263_775), "It and gemma-4-e2b need about 11.1 GB together, and this Mac gives models about 9.7 GB. Stop another model, or start it anyway.");
  // The working memory: beside another model, or alone.
  const image = model({ name: "sdxl-base-1.0", totalBytes: 6_938_092_443, served: true, notStarted: "with their working memory it and qwen3-0.6b need about 12.0 GB together, and this Mac has about 11.5 GB for models" });
  assert.equal(notStartedWords(image, 9_735_263_775), "With their working memory it and qwen3-0.6b need about 12.0 GB together, and this Mac has about 11.5 GB for models. Stop another model, or start it anyway.");
  const long = model({ name: "qwen3-4b-gguf", totalBytes: 2_497_291_800, served: true, notStarted: "with its working memory it needs about 12.2 GB, and this Mac has about 11.5 GB for models" });
  assert.equal(notStartedWords(long, 9_735_263_775), "With its working memory it needs about 12.2 GB, and this Mac has about 11.5 GB for models. Choose a smaller model, or start it anyway.");
  assert.equal(notStartedWords(model({ served: true, engineState: "ready" }), air), null);
  // The reason says it all: no second warning on its row.
  assert.equal(tooBig(big, air), null);
  assert.equal(tooBigBeside(beside, [beside], 9_735_263_775), null);
  // It holds no memory, so another model's row doesn't count it.
  const small = model({ name: "qwen3-4b-gguf", totalBytes: 2_497_291_800 });
  assert.equal(tooBigBeside(small, [big, small], air), null);
  // Start's answer names it, before a model that failed.
  const failed = model({ name: "x", served: true, engineState: "failed" });
  assert.deepEqual(startAnswer([failed, big], null), {
    headline: "qwen3.5-9b isn't started.",
    lede: "It needs more memory than this computer gives models. Its row below says what to do.",
    chat: false,
  });
  // A model that runs comes first.
  assert.equal(startAnswer([big, model({ name: "qwen3-4b-gguf", served: true, engineState: "ready" })], null, false).headline, "qwen3-4b-gguf is ready.");
});

test("serving a model that doesn't fit asks first, with Cancel first", () => {
  assert.equal(SERVE_ANYWAY.question("qwen3.5-9b"), "Serve qwen3.5-9b anyway?");
  assert.equal(SERVE_ANYWAY.words, "This model needs more memory than this computer gives models. It may slow the computer down or freeze it.");
  assert.deepEqual([SERVE_ANYWAY.keep, SERVE_ANYWAY.go], ["Cancel", "Serve anyway"]);
  // Only the service's refusal for want of memory asks; a model that can
  // never run here, and any other error, shows as an error.
  assert.equal(doesNotFit({ status: 409, code: "does_not_fit", message: "qwen3.5-9b needs more memory than this computer gives models" }), true);
  assert.equal(doesNotFit({ status: 409, code: "cannot_serve" }), false);
  assert.equal(doesNotFit(new Error("network down")), false);
  assert.equal(doesNotFit(null), false);
  // The page's own words keep to the budgets: a row's sentence of 12
  // words, a button of 4 starting with a verb.
  const words = (/** @type {string} */ s) => s.split(/\s+/).filter((w) => /[A-Za-z0-9]/.test(w)).length;
  for (const s of ["Choose a smaller model, or start it anyway.", "Stop another model, or start it anyway."]) assert.ok(words(s) <= 12, s);
  for (const b of [SERVE_ANYWAY.keep, SERVE_ANYWAY.go, "Start anyway"]) assert.ok(words(b) <= 4, b);
});

test("a row says what a model makes without doubling a plural", () => {
  assert.equal(registryWhat(model({ inputs: ["audio"], outputs: ["labels"], engines: ["pytorch"], totalBytes: 346e6 })), "Audio to labels, pytorch, 346 MB.");
  assert.equal(registryWhat(model({ outputs: ["relevance-score"] })), "Text to relevance-scores, llama.cpp, 2.5 GB.");
});

test("Start's answer names the model and the next step", () => {
  assert.deepEqual(startAnswer([model()], null), {
    headline: "Choose how this computer gets models.",
    lede: "Run one here, or use the ones other providers serve. Nothing goes on the network until you choose.",
    chat: false,
  });
  const fetching = model({ name: "qwen3-4b-gguf", served: true, engineState: "preparing", fetch: { state: "fetching", file: "q.gguf", doneBytes: 1.2e9, totalBytes: 2.5e9, via: "gateway", detail: null, pinned: false } });
  assert.deepEqual(startAnswer([fetching], null), {
    headline: "qwen3-4b-gguf is getting ready.",
    lede: "Downloading: 1.2 GB of 2.5 GB. Chat can use it once it starts.",
    chat: false,
  });
  const failed = model({ name: "qwen3.5-4b", served: true, engineState: "failed", fetch: { state: "failed", file: null, doneBytes: 0, totalBytes: 5e9, via: "gateway", detail: "HTTP 404", pinned: false } });
  assert.equal(startAnswer([failed], null).headline, "qwen3.5-4b didn't start.");
  assert.equal(startAnswer([failed, fetching], null).headline, "qwen3-4b-gguf is getting ready.", "the model under way comes first");
  const ready = model({ name: "qwen3-4b-gguf", served: true, engineState: "ready" });
  assert.deepEqual(startAnswer([failed, ready], { use: false, serve: false, models: 0 }), {
    headline: "qwen3-4b-gguf is ready.",
    lede: "Chat with it now. To offer it to others, choose Serve below.",
    chat: true,
  });
  assert.equal(startAnswer([ready], { use: true, serve: true, models: 1, on: true }).lede, "Chat with it now. Others on the network can use it too.");
  assert.equal(startAnswer([ready], { use: true, serve: true, models: 1 }).lede, "Chat with it now. The network offers it to others at its next check.");
  assert.equal(startAnswer([ready], { use: true, serve: true, models: 1, waiting: true }).lede, "Chat with it now. Link your 6529 account below so others can use it.");
  assert.equal(startAnswer([], { use: true, serve: false, models: 2 }).headline, "Chat uses models from other providers.");
  assert.equal(startAnswer([], { use: true, serve: false, models: 0 }).headline, "No provider offers a model yet.");
});

test("on a processor the engines can't run on, Start says so in one sentence and suggests no model", () => {
  // A tester's Raspberry Pi 4 "installed but then nothing": its Cortex-A72
  // is ARMv8.0, and every engine stopped at its first model.
  const pi = machine({ os: "linux", arch: "aarch64", memory_bytes: 8e9, cpu: { model: "", physical_cores: 4, logical_cores: 4, missing_features: ["asimddp", "fphp", "asimdhp"] } });
  assert.equal(cantRunWords(pi),
    "This processor can't run models: 6529 AI's engines need an ARM processor with dot-product instructions (ARMv8.2), such as a Raspberry Pi 5. A Raspberry Pi 4 is ARMv8.0.");
  assert.equal(lacksWords(pi), "This processor lacks asimddp, fphp and asimdhp. Models from other companies and IPFS need no engine, and work here.");
  const celeron = machine({ os: "linux", cpu: { model: "Intel(R) Celeron(R) N4020", physical_cores: 2, logical_cores: 2, missing_features: ["avx2", "fma", "f16c", "bmi2"] } });
  assert.equal(cantRunWords(celeron),
    "This processor can't run models: 6529 AI's engines need an x86-64 processor with AVX2 instructions, such as an Intel Core from 2013 on or an AMD Ryzen.");
  assert.equal(cantRunWords(machine({ arch: "riscv64", cpu: { model: "", physical_cores: 1, logical_cores: 1, missing_features: ["v"] } })),
    "This processor can't run models: it lacks v, which 6529 AI's engines need.");
  // A processor with what the engines need, or one the probe couldn't read.
  assert.equal(cantRunWords(machine()), null);
  assert.equal(lacksWords(machine()), null);
  assert.equal(cantRunWords(machine({ os: "linux", arch: "aarch64" })), null);

  // Every model this install would run is then refused by the API, so the
  // short list is empty; the answer points to models that need no engine.
  const refused = model({ engine: null, cannotServe: "this processor can't run 6529 AI's engines, which need an ARM processor with dot-product instructions (ARMv8.2), such as a Raspberry Pi 5; it lacks asimddp, fphp and asimdhp" });
  assert.deepEqual(startModels([refused], 4e9), []);
  assert.deepEqual(startAnswer([], null, false, false), {
    headline: "This processor can't run models.",
    lede: "Models from other companies still work here, with your own key.",
    chat: false,
    companies: true,
  });
  assert.deepEqual(startAnswer([], { use: false, serve: false, models: 0 }, true, false), {
    headline: "This processor can't run models.",
    lede: "Use models from other providers below, or a company's models with your own key.",
    chat: false,
    companies: true,
  });
  // Models from other providers need no engine here either.
  assert.deepEqual(startAnswer([], { use: true, serve: false, models: 2 }, true, false), {
    headline: "Chat uses models from other providers.",
    lede: "Pick one in Chat: its name ends in (on another computer).",
    chat: true,
  });
  // A model served before the processor was read fails with the service's
  // reason; the answer still says why, not "didn't start".
  const failed = model({ name: "qwen3-4b-gguf", served: true, engineState: "failed", engineDetail: refused.cannotServe });
  assert.equal(startAnswer([failed], null, false, false).headline, "This processor can't run models.");
  for (const a of [startAnswer([], null, false, false), startAnswer([failed], null, false, false)]) {
    assert.doesNotMatch(`${a.headline} ${a.lede}`, /network|provider|serve|account/i);
  }
});

test("with the network hidden from the page, Start and Chat speak of this computer alone", () => {
  const ready = model({ name: "qwen3-4b-gguf", served: true, engineState: "ready" });
  const using = { use: true, serve: true, models: 2, waiting: true };
  // Shown, as every config but the release's leaves it.
  assert.equal(startAnswer([ready], using).lede, "Chat with it now. Link your 6529 account below so others can use it.");
  assert.equal(startAnswer([ready], using, true).lede, "Chat with it now. Link your 6529 account below so others can use it.");
  assert.equal(startAnswer([], using, true).headline, "Chat uses models from other providers.");
  assert.equal(noChatModelWords(true), "Run one on this computer, or use models other providers serve.");
  // Hidden: no word of serving, other providers or the account.
  assert.deepEqual(startAnswer([ready], using, false), { headline: "qwen3-4b-gguf is ready.", lede: "Chat with it now.", chat: true });
  assert.deepEqual(startAnswer([], null, false), {
    headline: "Choose a model to run here.",
    lede: "Its files download once, then it runs on this computer.",
    chat: false,
  });
  assert.deepEqual(startAnswer([], using, false), startAnswer([], null, false), "a network the config left on changes nothing shown");
  const fetching = model({ name: "qwen3-4b-gguf", served: true, engineState: "preparing" });
  assert.deepEqual(startAnswer([fetching], null, false), startAnswer([fetching], null), "a model under way reads the same");
  assert.equal(noChatModelWords(false), "Run one on this computer.");
  for (const a of [startAnswer([ready], null, false), startAnswer([], null, false), { headline: "", lede: noChatModelWords(false) }]) {
    assert.doesNotMatch(`${a.headline} ${a.lede}`, /network|provider|serve|account/i);
  }
});

test("the Provider screen leaves out the network's sections while the page hides the network", () => {
  const ids = ["start", "machine", "registry", "network", "remote", "champions", "sessions", "ipfs", "egress"];
  const sections = ids.map((id) => ({ id }));
  assert.deepEqual(pageSections(sections, true).map((s) => s.id), ids);
  assert.deepEqual(pageSections(sections, false).map((s) => s.id), ["start", "machine", "registry", "sessions", "ipfs", "egress"]);
  assert.deepEqual(NETWORK_SECTIONS, ["network", "remote", "champions"]);
  // The ids are the sections' own.
  for (const [file, id] of [["provider-network.js", "network"], ["provider-remote.js", "remote"], ["provider-champions.js", "champions"]]) {
    const source = readFileSync(new URL(`../static/${file}`, import.meta.url), "utf8");
    assert.match(source, new RegExp(`id: "${id}"`), file);
  }
});

test("the network's ways, their bodies, and what is said before joining", () => {
  assert.equal(wayOf({ use: false, serve: false }), "off");
  assert.equal(wayOf({ use: true, serve: false }), "use");
  assert.equal(wayOf({ use: true, serve: true }), "serve");
  assert.deepEqual(networkBody("off"), { use: false, serve: false });
  assert.deepEqual(networkBody("use"), { use: true, serve: false });
  assert.deepEqual(networkBody("serve"), { use: true, serve: true });
  const joining = wayWarning("off", "use", "direct");
  assert.ok(joining && joining.includes("sees its IP address") && joining.includes("reads your prompts"), joining || "");
  const serving = wayWarning("use", "serve", "both");
  assert.ok(serving && serving.includes("sees its IP address") && serving.includes("lists that address for every peer"), serving || "");
  const viaTor = wayWarning("off", "use", "tor");
  assert.ok(viaTor && viaTor.includes("through Tor") && viaTor.includes("never this computer's") && !viaTor.includes("sees its IP address"), viaTor || "");
  const servingTor = wayWarning("off", "serve", "tor");
  assert.ok(servingTor && servingTor.includes("onion address") && servingTor.includes("never its IP address"), servingTor || "");
  for (const t of ["tor", "direct", "both"]) {
    assert.equal(wayWarning("use", "off", t), null, "leaving sends nothing new");
    assert.equal(wayWarning("serve", "use", t), null, "stopping serving sends nothing new; the page asks in its own words");
    assert.equal(wayWarning("use", "use", t), null);
  }
});

test("the network's row says how it stands, and why it waits or failed", () => {
  /** @param {Partial<NetworkChoiceView>} over @returns {NetworkChoiceView} */
  const choice = (over) => ({
    use: true, serve: false, fromPage: true, name: "6529-ai", providers: 2, added: 0, transport: "tor", transportFromPage: false,
    allowDirect: false, offer: null, offerFromPage: false, models: [], whom: { requireAccount: false, allowAccounts: [] }, whomFromPage: false,
    list: [{ key: "a", source: "config", contact: ["/ip4/198.51.100.7/tcp/4529"], account: null }], removed: [], failed: null, ...over,
  });
  assert.deepEqual(networkRow(choice({ use: false }), null), { tone: "off", word: "Off", words: "Nothing goes on the network." });
  assert.equal(networkRow(choice({}), null).word, "Starting");
  const failed = networkRow(choice({ failed: "the network didn't start: cannot listen on /ip4/0.0.0.0/udp/4529/quic-v1" }), null);
  assert.equal(failed.tone, "bad");
  assert.match(failed.words, /^The network didn't start: cannot listen/);
  assert.equal(networkRow(choice({ providers: 0, list: [] }), { peers: 0, providers: 0, waiting: null }).words, "No provider is listed yet; add one under Network.");
  assert.equal(networkRow(choice({}), { peers: 0, providers: 0, waiting: null }).words, "No peer is connected yet.");
  assert.equal(networkRow(choice({}), { peers: 2, providers: 0, waiting: null }).words, "No listed provider has answered yet.");
  const alone = networkRow(choice({ serve: true, providers: 0, list: [] }), { peers: 1, providers: 0, waiting: null });
  assert.deepEqual(alone, { tone: "ok", word: "Serving", words: "Computers that list this one can reach it." }, "a provider needs no list");
  assert.deepEqual(networkRow(choice({}), { peers: 3, providers: 1, waiting: null }), { tone: "ok", word: "On", words: "Other providers are in reach." });
  const waiting = networkRow(choice({ serve: true }), { peers: 1, providers: 1, waiting: "no signed authorization lists this computer's serving key: link it on the Keys screen" });
  assert.equal(waiting.word, "Waiting");
  assert.match(waiting.words, /6529 account is linked/);
  const other = networkRow(choice({ serve: true }), { peers: 1, providers: 1, waiting: "this computer's own document: a key's documents count at most once a minute" });
  assert.equal(other.words, "This computer's own document: a key's documents count at most once a minute.", "another reason is said as the service gives it");
  assert.equal(networkRow(choice({ serve: true }), { peers: 1, providers: 1, waiting: null }).word, "Serving");
});

test("each offer says what it does, for this computer or for others", () => {
  for (const offer of /** @type {const} */ (["inference", "vm", "hosting", "ipfs", "internet-access"])) {
    for (const serving of [false, true]) {
      const words = offerMeaning(offer, serving);
      assert.ok(words.endsWith("."), words);
      assert.ok(words.split(/\s+/).length <= 12, `a row's sentence is 12 words at most: ${words}`);
    }
  }
  assert.equal(offerMeaning("vm", true), "Others' agents run work sessions on this computer.");
  assert.equal(offerMeaning("internet-access", true), "Others' sessions reach the internet from your address.");
});

test("the territory box takes codes as people type them", () => {
  assert.deepEqual(parseTerritory(" de, us;fr  de"), ["DE", "US", "FR"]);
  assert.deepEqual(parseTerritory(""), []);
  assert.equal(territoryWords(["DE", "US"]), "DE and US.");
  assert.equal(territoryWords([]), "None stated, so licenses that exclude countries only warn.");
});

test("the pickers show only models that take requests now", () => {
  assert.equal(usable({ id: "a", state: "ready" }), true);
  assert.equal(usable({ id: "a", state: "failed" }), false);
  assert.equal(usable({ id: "a", state: "preparing" }), false);
  assert.equal(usable({ id: "a" }), true, "another server's list says no state");
});

test("Start's words keep to the screens' budgets", () => {
  // Headlines of 8 words at most, ledes of 20, as docs/ui-words.md sets.
  const words = (/** @type {string} */ s) => s.split(/\s+/).filter((w) => /[A-Za-z0-9]/.test(w)).length;
  const answers = [
    startAnswer([], null),
    startAnswer([], { use: true, serve: false, models: 1 }),
    startAnswer([], { use: true, serve: false, models: 0 }),
    startAnswer([model({ name: "x", served: true, engineState: "ready" })], { use: true, serve: true, models: 1, on: true }),
    startAnswer([model({ name: "x", served: true, engineState: "ready" })], { use: true, serve: true, models: 1 }),
    startAnswer([model({ name: "x", served: true, engineState: "failed" })], null),
    startAnswer([model({ name: "x", served: true, notStarted: "it needs about 6.6 GB, and this Mac gives models about 2.7 GB" })], null),
    startAnswer([], null, false),
    startAnswer([model({ name: "x", served: true, engineState: "ready" })], null, false),
  ];
  for (const a of answers) {
    assert.ok(words(a.headline) <= 8 && a.headline.endsWith("."), a.headline);
    assert.ok(words(a.lede) <= 20, a.lede);
  }
  // The page's own source holds no count as a section title.
  const source = readFileSync(new URL("../static/provider-registry.js", import.meta.url), "utf8");
  assert.doesNotMatch(source, /`\$\{list\.data\.length\} models`/);
});
