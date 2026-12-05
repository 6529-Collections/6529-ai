//! The bench's output: one JSON file per run, format `6529.ai.bench.v1`,
//! with the summaries computed from the raw samples it also keeps, and
//! the Markdown tables `bench table` prints from such files.

use serde::{Deserialize, Serialize};

/// The `format` of every file this code writes.
pub const FORMAT: &str = "6529.ai.bench.v1";

/// One run of the suite on one computer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub format: String,
    /// UTC, `2026-11-29T21:04:05Z`.
    pub started: String,
    pub ended: String,
    /// What the run measured: the service as it answered, and the
    /// package's build-info.json when the run found one.
    pub app: App,
    pub machine: Machine,
    /// Everything the suite was asked to do, so a rerun can ask the same.
    pub settings: Settings,
    pub models: Vec<ModelRecord>,
    pub chat: Vec<ChatResult>,
    pub images: Vec<ImageResult>,
    pub speech: Vec<SpeechResult>,
    pub sessions: Option<SessionsResult>,
    /// Conversations of several turns, for prompt reuse. Files from before
    /// this part have none.
    #[serde(default)]
    pub turns: Vec<TurnsResult>,
    /// The fixed questions' replies, to compare answers between settings.
    #[serde(default)]
    pub answers: Vec<AnswersResult>,
    /// Parts of the suite that didn't run, and why.
    pub skipped: Vec<Skipped>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct App {
    /// The service's version, from `GET /ai/v1/status`.
    pub version: String,
    /// The command line that ran the bench.
    pub bench_version: String,
    /// From build-info.json: the commit the package was built from, and
    /// whether the tree had changes.
    pub commit: Option<String>,
    pub dirty: Option<bool>,
    /// The package's target, such as `linux-x86_64-cuda`.
    pub target: Option<String>,
    /// The engines the package was built with.
    pub engines: Vec<EngineVersion>,
    /// The CUDA release a CUDA package carries.
    pub cuda: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineVersion {
    pub name: String,
    pub tag: Option<String>,
    pub commit: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    /// The cloud's name for the machine, such as `c8i.xlarge`, when the
    /// probe found one.
    pub instance_type: Option<String>,
    pub cloud: Option<String>,
    /// `linux`, `macos` or `windows`.
    pub os: String,
    /// The release, such as "Ubuntu 24.04.3 LTS" or "macOS 15.8.3".
    pub os_release: Option<String>,
    pub kernel: Option<String>,
    pub arch: String,
    pub cpu: String,
    pub logical_cores: u32,
    pub memory_bytes: u64,
    pub gpus: Vec<GpuRecord>,
    /// NVIDIA's driver, from nvidia-smi.
    pub driver: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuRecord {
    pub name: String,
    pub memory_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub chat: ChatSettings,
    pub image: ImageSettings,
    pub speech: SpeechSettings,
    pub sessions: SessionSettings,
    /// Whether the bench served each model itself, one at a time, and
    /// stopped serving it after.
    pub serve: bool,
    /// The run's own name for the service's settings, such as "q8_0
    /// cache", which `--label` gives and the tables put beside the
    /// computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Turns in each conversation of the turns part; 0 when it didn't run.
    #[serde(default)]
    pub turns: u32,
    /// Whether the answers part ran.
    #[serde(default)]
    pub answers: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatSettings {
    pub models: Vec<String>,
    pub prompt: String,
    pub max_tokens: u32,
    /// Streams at once, each level in turn.
    pub streams: Vec<u32>,
    /// Rounds of each level: every stream sends this many requests.
    pub rounds: Vec<u32>,
    pub temperature: f64,
    pub seed: u64,
    /// llama.cpp's `ignore_eos`, so every reply runs to `max_tokens`.
    pub ignore_eos: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageSettings {
    pub model: Option<String>,
    pub prompt: String,
    pub size: String,
    pub steps: u32,
    pub seed: u64,
    /// Images made one after another; the first counts apart.
    pub count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechSettings {
    pub model: Option<String>,
    /// The WAV file given, by its SHA-256 and its length in seconds, and
    /// the minute made from it.
    pub source_sha256: Option<String>,
    pub source_seconds: Option<f64>,
    pub minute_sha256: Option<String>,
    pub seconds: f64,
    pub language: String,
    pub count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionSettings {
    /// Sessions started cold, one after another.
    pub cold: u32,
    /// Sleeps and wakes of one session.
    pub wakes: u32,
}

/// A model the suite used: its files by hash, and what the fit check said.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelRecord {
    pub name: String,
    /// `chat`, `image` or `speech`.
    pub part: String,
    pub engine: Option<String>,
    pub manifest_cid: Option<String>,
    pub files: Vec<FileRecord>,
    pub fit: Fit,
    /// Seconds from the serve call until the engine was ready, its
    /// download included, when the bench served it.
    pub ready_seconds: Option<f64>,
    /// Why the model didn't run, when it didn't.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FileRecord {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// The fit check's verdict on a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    /// `fits`, `does_not_fit`, or `not_checked` when the bench didn't
    /// serve the model and the service gave no verdict.
    pub verdict: String,
    /// The service's words when it held the model back.
    pub words: Option<String>,
}

/// One chat model at each number of streams.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatResult {
    pub model: String,
    pub levels: Vec<Level>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub streams: u32,
    pub rounds: u32,
    pub requests: Vec<StreamSample>,
    pub summary: LevelSummary,
}

/// One streamed reply.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamSample {
    /// Seconds from sending the request to the first chunk with text,
    /// reasoning or a tool call.
    pub ttft_s: Option<f64>,
    /// `usage.completion_tokens`.
    pub completion_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    /// Tokens after the first over the seconds from the first to the last.
    pub tokens_per_s: Option<f64>,
    /// Seconds from sending the request to the reply's end.
    pub seconds: f64,
    pub error: Option<String>,
    /// What llama.cpp's `timings` said of the request, when the stream
    /// carried them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<Timings>,
}

/// The counts in llama-server's `timings` object.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timings {
    /// Prompt tokens taken from the cache.
    pub cache_n: Option<u64>,
    /// Prompt tokens the engine computed.
    pub prompt_n: Option<u64>,
    pub prompt_ms: Option<f64>,
    /// Tokens a draft model proposed, and how many the model kept.
    pub draft_n: Option<u64>,
    pub draft_n_accepted: Option<u64>,
}

/// One chat model's conversations of the turns part.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnsResult {
    pub model: String,
    /// Each turn's reply, in order: the time to its first token and what
    /// the engine reused of its prompt.
    pub turns: Vec<Turn>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub sample: StreamSample,
    /// The reply's text, as the next turn sends it back.
    pub text: String,
}

/// One chat model's replies to the fixed questions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnswersResult {
    pub model: String,
    pub replies: Vec<Answer>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// The question's number in the bench's list.
    pub id: u32,
    pub text: String,
    /// Whether the reply holds the expected answer.
    pub right: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LevelSummary {
    pub ok: u32,
    pub errors: u32,
    pub ttft_p50_s: Option<f64>,
    pub ttft_p90_s: Option<f64>,
    pub tokens_per_s_p50: Option<f64>,
    pub tokens_per_s_min: Option<f64>,
    /// Completion tokens of every reply of a round over the round's
    /// seconds, from its first request to its last reply's end, as the
    /// median of the rounds.
    pub throughput_tokens_per_s: Option<f64>,
    pub completion_tokens_min: Option<u64>,
    pub completion_tokens_max: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageResult {
    pub model: String,
    pub runs: Vec<TimedRun>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeechResult {
    pub model: String,
    pub runs: Vec<TimedRun>,
}

/// One image or one transcription.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimedRun {
    pub seconds: f64,
    /// The image's bytes, or the transcript's characters.
    pub size: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionsResult {
    /// The image the sessions booted, by its name in the images folder.
    pub image: String,
    pub image_digest: String,
    pub cold: Vec<ColdStart>,
    pub wakes: Vec<Wake>,
    /// Why sleep and wake didn't run, when they didn't.
    pub wake_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColdStart {
    /// Seconds of `POST /ai/v1/vm/sessions`, until the session runs.
    pub start_s: Option<f64>,
    /// Seconds of the first `exec` of `true` in it after that.
    pub first_exec_s: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Wake {
    pub sleep_s: Option<f64>,
    pub wake_s: Option<f64>,
    /// Seconds of an `exec` of `true` once it woke.
    pub exec_s: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    pub part: String,
    pub why: String,
}

/// The value at quantile `q`, by the nearest rank of the sorted values.
pub fn quantile(values: &[f64], q: f64) -> Option<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let rank = (q * v.len() as f64).ceil() as usize;
    Some(v[rank.clamp(1, v.len()) - 1])
}

/// The level's summary, from its samples and each round's wall time.
pub fn summarize(samples: &[StreamSample], round_walls: &[(u64, f64)]) -> LevelSummary {
    let ok: Vec<&StreamSample> = samples.iter().filter(|s| s.error.is_none()).collect();
    let ttft: Vec<f64> = ok.iter().filter_map(|s| s.ttft_s).collect();
    let tps: Vec<f64> = ok.iter().filter_map(|s| s.tokens_per_s).collect();
    let tokens: Vec<u64> = ok.iter().filter_map(|s| s.completion_tokens).collect();
    let rates: Vec<f64> =
        round_walls.iter().filter(|(_, wall)| *wall > 0.0).map(|(tokens, wall)| *tokens as f64 / wall).collect();
    LevelSummary {
        ok: ok.len() as u32,
        errors: (samples.len() - ok.len()) as u32,
        ttft_p50_s: quantile(&ttft, 0.5),
        ttft_p90_s: quantile(&ttft, 0.9),
        tokens_per_s_p50: quantile(&tps, 0.5),
        tokens_per_s_min: tps.iter().copied().reduce(f64::min),
        throughput_tokens_per_s: quantile(&rates, 0.5),
        completion_tokens_min: tokens.iter().copied().min(),
        completion_tokens_max: tokens.iter().copied().max(),
    }
}

/// Checks that a file is this format and holds what a reader of the page
/// needs to compare runs. Returns what is missing.
pub fn check(run: &Run) -> Result<(), String> {
    let mut missing = Vec::new();
    if run.format != FORMAT {
        return Err(format!("format is {:?}, not {FORMAT}", run.format));
    }
    if run.app.version.is_empty() {
        missing.push("app.version");
    }
    if run.machine.os.is_empty() {
        missing.push("machine.os");
    }
    if run.started.is_empty() || run.ended.is_empty() {
        missing.push("started and ended");
    }
    for c in &run.chat {
        if !run.models.iter().any(|m| m.name == c.model) {
            missing.push("a models entry for each chat model");
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("missing {}", missing.join(", ")))
    }
}

fn num(v: Option<f64>, places: usize) -> String {
    match v {
        Some(x) => format!("{x:.places$}"),
        None => "-".into(),
    }
}

/// What a page's row calls the computer: its instance type, else its OS
/// and processor.
pub fn machine_name(m: &Machine) -> String {
    m.instance_type.clone().unwrap_or_else(|| format!("{} {}", m.os, m.arch))
}

/// A row's computer: its name, and the run's label when it has one.
fn row_name(r: &Run) -> String {
    match &r.settings.label {
        Some(l) => format!("{}, {l}", machine_name(&r.machine)),
        None => machine_name(&r.machine),
    }
}

/// The engines' column: the GPU, or the CPU's cores.
fn runs_on(m: &Machine) -> String {
    match m.gpus.first() {
        Some(g) => g.name.clone(),
        None => format!("CPU, {} threads", m.logical_cores),
    }
}

/// The Markdown tables of `bench table`: the computers, then chat, images,
/// speech, sessions and the fit check, one row per run and model.
pub fn tables(runs: &[Run]) -> String {
    let mut out = String::new();
    out.push_str("| Computer | Runs on | Memory | OS | Version | Date |\n| --- | --- | --- | --- | --- | --- |\n");
    for r in runs {
        let os = r.machine.os_release.clone().unwrap_or_else(|| r.machine.os.clone());
        let date = r.started.get(..10).unwrap_or(&r.started);
        out.push_str(&format!(
            "| {} | {} | {:.1} GB | {} | `{}` | {} |\n",
            row_name(r),
            runs_on(&r.machine),
            r.machine.memory_bytes as f64 / 1e9,
            os,
            r.app.version,
            date
        ));
    }
    out.push_str(
        "\n| Computer | Model | Streams | Time to first token, median s | Tokens/s per stream, median | Total tokens/s | Errors |\n\
         | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for r in runs {
        for c in &r.chat {
            for l in &c.levels {
                let s = &l.summary;
                out.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} |\n",
                    row_name(r),
                    c.model,
                    l.streams,
                    num(s.ttft_p50_s, 2),
                    num(s.tokens_per_s_p50, 1),
                    num(s.throughput_tokens_per_s, 1),
                    s.errors
                ));
            }
        }
    }
    let timed = |title: &str, rows: Vec<(String, String, &[TimedRun])>| {
        let mut t = format!("\n| Computer | Model | {title} | Error |\n| --- | --- | --- | --- |\n");
        for (machine, model, runs) in rows {
            let ok: Vec<String> =
                runs.iter().filter(|r| r.error.is_none()).map(|r| format!("{:.1}", r.seconds)).collect();
            let err = runs.iter().find_map(|r| r.error.clone()).unwrap_or_else(|| "-".into());
            let secs = if ok.is_empty() { "-".to_string() } else { ok.join(", ") };
            t.push_str(&format!("| {machine} | {model} | {secs} | {} |\n", short(&err)));
        }
        t
    };
    out.push_str(&timed(
        "Seconds per image",
        runs.iter()
            .flat_map(|r| r.images.iter().map(move |i| (machine_name(&r.machine), i.model.clone(), i.runs.as_slice())))
            .collect(),
    ));
    out.push_str(&timed(
        "Seconds per minute of audio",
        runs.iter()
            .flat_map(|r| r.speech.iter().map(move |s| (machine_name(&r.machine), s.model.clone(), s.runs.as_slice())))
            .collect(),
    ));
    out.push_str(
        "\n| Computer | Image | Cold start, median s | First command, median s | Sleep, median s | Wake, median s |\n\
         | --- | --- | --- | --- | --- | --- |\n",
    );
    for r in runs {
        let Some(s) = &r.sessions else { continue };
        let med = |v: Vec<f64>| num(quantile(&v, 0.5), 2);
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            machine_name(&r.machine),
            s.image,
            med(s.cold.iter().filter_map(|c| c.start_s).collect()),
            med(s.cold.iter().filter_map(|c| c.first_exec_s).collect()),
            med(s.wakes.iter().filter_map(|w| w.sleep_s).collect()),
            med(s.wakes.iter().filter_map(|w| w.wake_s).collect()),
        ));
    }
    out.push_str(&turns_table(runs));
    out.push_str(&answers_table(runs));
    out.push_str(
        "\n| Computer | Model | Fit check | Its words | Ready, s | Ran |\n| --- | --- | --- | --- | --- | --- |\n",
    );
    for r in runs {
        for m in &r.models {
            let words = m.fit.words.clone().unwrap_or_else(|| "-".into());
            let ran = match &m.error {
                None => "yes".to_string(),
                Some(e) => format!("no: {}", short(e)),
            };
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                machine_name(&r.machine),
                m.name,
                m.fit.verdict,
                short(&words),
                num(m.ready_seconds, 1),
                ran
            ));
        }
    }
    out
}

/// The turns part: for each run and model, the first turn's time to its
/// first token, then the median of the later turns', and the prompt
/// tokens of the later turns that the engine computed and that it took
/// from its cache, as llama.cpp's timings count them.
fn turns_table(runs: &[Run]) -> String {
    let rows: Vec<String> = runs
        .iter()
        .flat_map(|r| r.turns.iter().map(move |c| (r, c)))
        .map(|(r, c)| {
            let first = c.turns.first().and_then(|t| t.sample.ttft_s);
            let later: Vec<&Turn> = c.turns.iter().skip(1).collect();
            let ttft: Vec<f64> = later.iter().filter_map(|t| t.sample.ttft_s).collect();
            let sum = |f: fn(&Timings) -> Option<u64>| -> String {
                let v: Vec<u64> = later.iter().filter_map(|t| t.sample.timings.as_ref().and_then(f)).collect();
                if v.len() == later.len() && !v.is_empty() {
                    v.iter().sum::<u64>().to_string()
                } else {
                    "-".into()
                }
            };
            let errors = c.turns.iter().filter(|t| t.sample.error.is_some()).count();
            format!(
                "| {} | {} | {} | {} | {} | {} | {} | {errors} |\n",
                row_name(r),
                c.model,
                c.turns.len(),
                num(first, 2),
                num(quantile(&ttft, 0.5), 2),
                sum(|t| t.prompt_n),
                sum(|t| t.cache_n),
            )
        })
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    let mut t = String::from(
        "\n| Computer | Model | Turns | First token, turn 1, s | First token, later turns, median s | \
         Prompt tokens computed, later turns | Prompt tokens from the cache, later turns | Errors |\n\
         | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    t.extend(rows);
    t
}

/// The answers part: for each run and model, the replies that hold the
/// expected answer, and how many replies match those of the first run in
/// `runs` on the same computer with the same model, by text and by
/// whether they are right.
fn answers_table(runs: &[Run]) -> String {
    let base = |r: &Run, model: &str| -> Option<(usize, usize)> {
        let b = runs.iter().find(|b| {
            machine_name(&b.machine) == machine_name(&r.machine) && b.answers.iter().any(|x| x.model == model)
        })?;
        Some((runs.iter().position(|x| std::ptr::eq(x, b))?, b.answers.iter().position(|x| x.model == model)?))
    };
    let mut rows = Vec::new();
    for (i, r) in runs.iter().enumerate() {
        for a in &r.answers {
            let total = a.replies.len();
            let right = a.replies.iter().filter(|x| x.right).count();
            let errors = a.replies.iter().filter(|x| x.error.is_some()).count();
            let (same_text, same_verdict) = match base(r, &a.model) {
                Some((bi, ba)) if bi != i => {
                    let b = &runs[bi].answers[ba];
                    let pair = |x: &Answer| b.replies.iter().find(|y| y.id == x.id);
                    let text = a.replies.iter().filter(|x| pair(x).is_some_and(|y| y.text == x.text)).count();
                    let verdict = a.replies.iter().filter(|x| pair(x).is_some_and(|y| y.right == x.right)).count();
                    (format!("{text} of {total}"), format!("{verdict} of {total}"))
                }
                _ => ("-".into(), "-".into()),
            };
            rows.push(format!(
                "| {} | {} | {right} of {total} | {same_text} | {same_verdict} | {errors} |\n",
                row_name(r),
                a.model
            ));
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    let mut t = String::from(
        "\n| Computer | Model | Right | Same text as the first run | Same verdict as the first run | Errors |\n\
         | --- | --- | --- | --- | --- | --- |\n",
    );
    t.extend(rows);
    t
}

/// A cell under 40 words, with no `|` to break the table.
fn short(s: &str) -> String {
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut t = words.iter().take(30).copied().collect::<Vec<_>>().join(" ");
    if words.len() > 30 {
        t.push_str(" ...");
    }
    t.replace('|', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(ttft: f64, tokens: u64, tps: f64) -> StreamSample {
        StreamSample {
            ttft_s: Some(ttft),
            completion_tokens: Some(tokens),
            prompt_tokens: Some(40),
            tokens_per_s: Some(tps),
            seconds: ttft + tokens as f64 / tps,
            error: None,
            timings: None,
        }
    }

    #[test]
    fn quantiles_take_the_nearest_rank() {
        let v = [5.0, 1.0, 4.0, 2.0, 3.0];
        assert_eq!(quantile(&v, 0.5), Some(3.0));
        assert_eq!(quantile(&v, 0.9), Some(5.0));
        assert_eq!(quantile(&v, 0.0), Some(1.0));
        assert_eq!(quantile(&[2.0, 1.0], 0.5), Some(1.0));
        assert_eq!(quantile(&[], 0.5), None);
        assert_eq!(quantile(&[f64::NAN], 0.5), None);
    }

    #[test]
    fn a_level_sums_its_rounds_and_leaves_errors_out() {
        let mut samples = vec![sample(0.2, 128, 40.0), sample(0.4, 128, 30.0), sample(0.3, 120, 35.0)];
        samples.push(StreamSample { seconds: 1.0, error: Some("HTTP 503".into()), ..StreamSample::default() });
        let s = summarize(&samples, &[(376, 4.0), (256, 2.0)]);
        assert_eq!((s.ok, s.errors), (3, 1));
        assert_eq!(s.ttft_p50_s, Some(0.3));
        assert_eq!(s.ttft_p90_s, Some(0.4));
        assert_eq!(s.tokens_per_s_p50, Some(35.0));
        assert_eq!(s.tokens_per_s_min, Some(30.0));
        // 94 and 128 tokens a second; the median of two is the lower.
        assert_eq!(s.throughput_tokens_per_s, Some(94.0));
        assert_eq!((s.completion_tokens_min, s.completion_tokens_max), (Some(120), Some(128)));
    }

    fn run() -> Run {
        let mut r = Run {
            format: FORMAT.into(),
            started: "2026-11-29T21:00:00Z".into(),
            ended: "2026-11-29T21:30:00Z".into(),
            ..Run::default()
        };
        r.app.version = "0.1.0-rc.7".into();
        r.machine = Machine {
            instance_type: Some("c8i.xlarge".into()),
            os: "linux".into(),
            arch: "x86_64".into(),
            logical_cores: 4,
            memory_bytes: 8_153_088_000,
            ..Machine::default()
        };
        r.models.push(ModelRecord {
            name: "qwen3-0.6b".into(),
            part: "chat".into(),
            fit: Fit { verdict: "fits".into(), words: None },
            ..ModelRecord::default()
        });
        r.models.push(ModelRecord {
            name: "sdxl-base-1.0".into(),
            part: "image".into(),
            fit: Fit { verdict: "does_not_fit".into(), words: Some("it needs about 6.9 GB | more".into()) },
            error: Some("held back".into()),
            ..ModelRecord::default()
        });
        let samples = vec![sample(0.25, 128, 41.0)];
        let summary = summarize(&samples, &[(128, 3.4)]);
        r.chat.push(ChatResult {
            model: "qwen3-0.6b".into(),
            levels: vec![Level { streams: 1, rounds: 1, requests: samples, summary }],
        });
        r
    }

    #[test]
    fn a_run_round_trips_through_json_and_passes_its_check() {
        let r = run();
        let text = serde_json::to_string_pretty(&r).unwrap();
        let back: Run = serde_json::from_str(&text).unwrap();
        assert_eq!(back, r);
        check(&back).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        // The names a reader's script looks for.
        assert_eq!(v["format"], FORMAT);
        assert_eq!(v["chat"][0]["levels"][0]["summary"]["ttft_p50_s"], 0.25);
        assert_eq!(v["models"][1]["fit"]["verdict"], "does_not_fit");
    }

    #[test]
    fn the_check_names_what_is_missing() {
        let mut r = run();
        r.format = "other".into();
        assert!(check(&r).unwrap_err().contains("format"));
        let mut r = run();
        r.app.version.clear();
        r.models.clear();
        let err = check(&r).unwrap_err();
        assert!(err.contains("app.version") && err.contains("models entry"), "{err}");
    }

    #[test]
    fn tables_have_a_row_per_run_and_model() {
        let t = tables(&[run()]);
        assert!(t.contains("| c8i.xlarge | CPU, 4 threads | 8.2 GB | linux | `0.1.0-rc.7` | 2026-11-29 |"), "{t}");
        assert!(t.contains("| c8i.xlarge | qwen3-0.6b | 1 | 0.25 | 41.0 | 37.6 | 0 |"), "{t}");
        // A pipe in the service's words can't split the cell.
        assert!(
            t.contains(
                "| c8i.xlarge | sdxl-base-1.0 | does_not_fit | it needs about 6.9 GB / more | - | no: held back |"
            ),
            "{t}"
        );
        assert!(t.contains("| c8i.xlarge | qwen3-0.6b | fits | - | - | yes |"), "{t}");
    }
}
