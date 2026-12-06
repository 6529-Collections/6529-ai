//! The turns part: one conversation of several turns with each chat
//! model, each request sending the whole conversation again, as the chat
//! page does. It measures what llama-server reuses of a prompt it has
//! seen.
//!
//! The chat page sends a reply back without its reasoning, and a chat
//! template renders an earlier reply differently from the way the model
//! wrote it: Qwen3's leaves out the empty `<think>` block that came before
//! the answer. So the cached prompt and the next one share a prefix only
//! up to the start of the last reply. llama-server's `--cache-reuse`
//! finds the reply's tokens further on in the cache and moves them, where
//! without it the engine computes them again.

use std::time::Duration;

use serde_json::{json, Value};

use super::report::{Turn, TurnsResult};
use super::{stream_reply, Service, SEED};

/// The conversation's system message: about 250 tokens, the same in
/// every turn.
pub const SYSTEM: &str = "You help the members of a walking club plan day walks in hill country. \
     The club walks on Saturdays, starts at 9:00, and returns by 17:00. Members range from 20 to 75 years old. \
     Every walk keeps to marked paths, stays under 18 kilometres, and climbs no more than 700 metres in all. \
     The club carries a first aid kit, a map, a compass and a charged phone on every walk. \
     Walks stop for lunch for 45 minutes, and for 10 minutes each hour. \
     In wet weather the club avoids steep descents on grass and rock. \
     In hot weather it starts at 8:00 and carries two litres of water for each person. \
     When you answer, keep to the club's rules, use kilometres and metres, and keep each answer under 120 words. \
     Write plain sentences without lists or headings.";

/// The user's messages, one for each turn, each building on the replies
/// before it.
pub const QUESTIONS: [&str; 6] = [
    "Plan a walk of about 14 kilometres for this Saturday. Name the stages and how long each takes.",
    "The forecast now says rain after 13:00. How would you change the plan?",
    "Two members walk slowly. How much time should we add, and where?",
    "Which of the stages you named needs the most care in the wet, and why?",
    "Write a short message to the members with the start time, what to bring and the plan.",
    "One member asks whether dogs can come. Answer for the club in two sentences.",
];

/// The longest reply of a turn. Replies end on their own: the rules ask
/// for under 120 words.
pub const REPLY_TOKENS: u32 = 256;

/// A turn's request: the conversation so far, streamed with its usage.
/// Thinking is off where the chat template takes `enable_thinking`, so
/// each reply is an answer that the next turn sends back.
pub fn body(model: &str, messages: &[Value]) -> Value {
    json!({
        "model": model,
        "messages": messages,
        "max_tokens": REPLY_TOKENS,
        "temperature": 0,
        "seed": SEED,
        "stream": true,
        "stream_options": {"include_usage": true},
        "chat_template_kwargs": {"enable_thinking": false},
    })
}

/// Runs the conversation with `model`, `turns` of `QUESTIONS` long.
pub async fn run(api: &Service, model: &str, turns: u32) -> TurnsResult {
    let url = format!("{}/v1/chat/completions", api.url());
    let mut messages = vec![json!({"role": "system", "content": SYSTEM})];
    let mut out = TurnsResult { model: model.into(), turns: Vec::new() };
    for (i, q) in QUESTIONS.iter().take(turns as usize).enumerate() {
        messages.push(json!({"role": "user", "content": q}));
        let (sample, text) = stream_reply(api.client(), url.clone(), api.token(), body(model, &messages)).await;
        eprintln!(
            "bench: {model}, turn {}: first token {} s, {} prompt tokens computed",
            i + 1,
            sample.ttft_s.map_or("-".into(), |v| format!("{v:.2}")),
            sample.timings.as_ref().and_then(|t| t.prompt_n).map_or("-".into(), |n| n.to_string()),
        );
        let failed = sample.error.is_some();
        messages.push(json!({"role": "assistant", "content": text.trim()}));
        out.turns.push(Turn { sample, text });
        if failed {
            break;
        }
        // A pause between turns, as a person reading the reply would leave.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_sends_the_conversation_with_thinking_off() {
        let m = vec![json!({"role": "system", "content": SYSTEM}), json!({"role": "user", "content": QUESTIONS[0]})];
        let b = body("m", &m);
        assert_eq!(b["messages"].as_array().unwrap().len(), 2);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(b["stream_options"]["include_usage"], true);
        assert!(b.get("ignore_eos").is_none(), "a reply ends where the model ends it");
    }
}
