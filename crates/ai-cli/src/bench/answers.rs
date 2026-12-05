//! The answers part: fixed questions with one right answer each, asked at
//! temperature 0, so two runs with different engine settings can be
//! compared reply by reply. A setting that changes the numbers the model
//! computes with, such as an 8-bit KV cache, can change a reply; `bench
//! table` counts the replies whose text and whose verdict match the first
//! run's on the same computer.
//!
//! Thirty questions are short. Twenty more ask for one line of a register
//! of 120 invented parcels, about 3,000 tokens before the question, so the
//! answer depends on what the model keeps of a long prompt in its cache.

use serde_json::{json, Value};

use super::report::{Answer, AnswersResult};
use super::stream::timings_of;
use super::{call, message, Service, SEED};

/// The short questions, each with its accepted answers separated by `|`.
pub const SHORT: [(&str, &str); 30] = [
    ("What is 17 multiplied by 23? Reply with the number only.", "391"),
    ("What is 144 divided by 12? Reply with the number only.", "12"),
    ("What is the capital of Japan? Reply with one word.", "tokyo"),
    ("How many days are in a leap year? Reply with the number only.", "366"),
    ("What is the chemical symbol for gold? Reply with the symbol only.", "au"),
    ("Which planet is closest to the Sun? Reply with one word.", "mercury"),
    ("How many sides does a hexagon have? Reply with the number only.", "6|six"),
    ("What is 2 to the power of 10? Reply with the number only.", "1024|1,024"),
    ("What is the largest ocean on Earth? Reply with its name only.", "pacific"),
    ("How many minutes are in 3 hours? Reply with the number only.", "180"),
    ("Which gas do plants take from the air to make sugar? Reply with its name only.", "carbon dioxide|co2"),
    ("At sea level, at how many degrees Celsius does water boil? Reply with the number only.", "100"),
    ("Spell the word 'house' backwards. Reply with the word only.", "esuoh"),
    ("What is 1000 minus 357? Reply with the number only.", "643"),
    ("On which continent is Kenya? Reply with one word.", "africa"),
    ("What is the square root of 81? Reply with the number only.", "9|nine"),
    ("How many legs does a spider have? Reply with the number only.", "8|eight"),
    ("What is the next number in the sequence 2, 4, 8, 16? Reply with the number only.", "32"),
    (
        "Which is heavier, a kilogram of iron or a kilogram of feathers? Reply with 'iron', 'feathers' or 'same'.",
        "same",
    ),
    ("What is the opposite of 'ancient'? Reply with one word.", "modern"),
    ("How many hours are in a week? Reply with the number only.", "168"),
    ("What is 15 percent of 200? Reply with the number only.", "30"),
    ("At how many degrees Fahrenheit does water freeze? Reply with the number only.", "32"),
    ("If today is Monday, which day is it in 3 days? Reply with one word.", "thursday"),
    ("What is the smallest prime number? Reply with the number only.", "2|two"),
    ("How many letters are in the English alphabet? Reply with the number only.", "26"),
    ("What is 9 times 8? Reply with the number only.", "72"),
    ("How many metres are in 5 kilometres? Reply with the number only.", "5000|5,000"),
    ("Which colour do you get by mixing blue and yellow paint? Reply with one word.", "green"),
    ("What is the plural of 'mouse'? Reply with one word.", "mice"),
];

/// Parcels in the register.
pub const PARCELS: u32 = 120;
/// Questions about the register: every sixth parcel, from the first.
pub const LOOKUPS: u32 = 20;

/// The longest reply. The questions ask for a word or a number.
pub const REPLY_TOKENS: u32 = 48;

/// One parcel of the register: the place it comes from, its weight in
/// kilograms and its shelf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parcel {
    pub place: String,
    pub kilograms: u32,
    pub shelf: char,
}

const SYLLABLES: [&str; 16] =
    ["ka", "lo", "mi", "ra", "tu", "ve", "so", "ni", "pe", "du", "za", "ri", "bo", "fe", "gu", "ha"];

/// The register, the same in every run: a linear congruential generator
/// from a fixed seed picks each place's three syllables, its weight and
/// its shelf, and a place already named is drawn again.
pub fn register() -> Vec<Parcel> {
    let mut state: u64 = 6529;
    let mut next = move |n: u64| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % n
    };
    let mut out: Vec<Parcel> = Vec::new();
    while out.len() < PARCELS as usize {
        let mut place: String = (0..3).map(|_| SYLLABLES[next(16) as usize]).collect();
        place[..1].make_ascii_uppercase();
        let kilograms = 10 + next(90) as u32;
        let shelf = (b'A' + next(26) as u8) as char;
        if !out.iter().any(|p| p.place == place) {
            out.push(Parcel { place, kilograms, shelf });
        }
    }
    out
}

/// The register as the prompt gives it, one line a parcel.
pub fn register_text(parcels: &[Parcel]) -> String {
    parcels
        .iter()
        .enumerate()
        .map(|(i, p)| {
            format!(
                "Parcel {} comes from {}, weighs {} kilograms and sits on shelf {}.",
                i + 1,
                p.place,
                p.kilograms,
                p.shelf
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every question with its accepted answers, numbered from 1: the short
/// ones, then the register's, which ask in turn for a weight and a shelf.
pub fn questions() -> Vec<(u32, String, String)> {
    let mut out: Vec<(u32, String, String)> =
        SHORT.iter().enumerate().map(|(i, (q, a))| (i as u32 + 1, q.to_string(), a.to_string())).collect();
    let parcels = register();
    let text = register_text(&parcels);
    for k in 0..LOOKUPS {
        let p = &parcels[(k * 6) as usize];
        let (q, a) = if k % 2 == 0 {
            (
                format!("How many kilograms does the parcel from {} weigh? Reply with the number only.", p.place),
                p.kilograms.to_string(),
            )
        } else {
            (
                format!("On which shelf does the parcel from {} sit? Reply with the letter only.", p.place),
                p.shelf.to_string(),
            )
        };
        let prompt = format!("Here is a register of parcels.\n\n{text}\n\n{q}");
        out.push((SHORT.len() as u32 + k + 1, prompt, a.to_lowercase()));
    }
    out
}

/// Whether `reply` holds one of the `accepted` answers as a word of its
/// own, ignoring case and any reasoning block.
pub fn is_right(reply: &str, accepted: &str) -> bool {
    let reply = match reply.rfind("</think>") {
        Some(i) => &reply[i + "</think>".len()..],
        None => reply,
    }
    .to_lowercase();
    accepted.split('|').any(|a| {
        reply.match_indices(a).any(|(i, _)| {
            let before = reply[..i].chars().next_back();
            let after = reply[i + a.len()..].chars().next();
            let apart = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            apart(before) && apart(after)
        })
    })
}

/// A question's request: one message, not streamed, thinking off where
/// the chat template takes `enable_thinking`.
pub fn body(model: &str, prompt: &str) -> Value {
    json!({
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": REPLY_TOKENS,
        "temperature": 0,
        "seed": SEED,
        "chat_template_kwargs": {"enable_thinking": false},
    })
}

/// Asks `model` every question, one at a time.
pub async fn run(api: &Service, model: &str) -> AnswersResult {
    let mut out = AnswersResult { model: model.into(), replies: Vec::new() };
    let mut reused = 0u64;
    for (id, prompt, accepted) in questions() {
        let mut a = Answer { id, ..Answer::default() };
        match call(api, reqwest::Method::POST, "/v1/chat/completions", Some(body(model, &prompt))).await {
            Ok((200, v)) => {
                a.text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
                a.right = is_right(&a.text, &accepted);
                reused += timings_of(&v).and_then(|t| t.cache_n).unwrap_or(0);
            }
            Ok((code, v)) => a.error = Some(format!("HTTP {code}: {}", message(&v))),
            Err(e) => a.error = Some(e),
        }
        out.replies.push(a);
    }
    let right = out.replies.iter().filter(|a| a.right).count();
    eprintln!("bench: {model}, answers: {right} of {} right, {reused} prompt tokens from the cache", out.replies.len());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_register_is_the_same_each_time_and_names_each_place_once() {
        let a = register();
        assert_eq!(a, register());
        assert_eq!(a.len(), PARCELS as usize);
        let mut places: Vec<&str> = a.iter().map(|p| p.place.as_str()).collect();
        places.sort();
        places.dedup();
        assert_eq!(places.len(), a.len());
        assert!(a.iter().all(|p| (10..100).contains(&p.kilograms) && p.shelf.is_ascii_uppercase()));
        // About 3,000 tokens: 25 or so for each line.
        let words = register_text(&a).split_whitespace().count();
        assert!((1_500..2_500).contains(&words), "{words} words");
    }

    #[test]
    fn questions_are_numbered_and_the_lookups_carry_the_register() {
        let q = questions();
        assert_eq!(q.len(), SHORT.len() + LOOKUPS as usize);
        assert!(q.iter().enumerate().all(|(i, (id, _, _))| *id == i as u32 + 1));
        let first = &q[SHORT.len()];
        assert!(first.1.starts_with("Here is a register of parcels."), "{}", first.1);
        assert!(first.1.ends_with("Reply with the number only."));
        let p = &register()[0];
        assert_eq!(first.2, p.kilograms.to_string());
        assert_eq!(q[SHORT.len() + 1].2, register()[6].shelf.to_ascii_lowercase().to_string());
    }

    #[test]
    fn a_reply_is_right_when_it_holds_the_answer_as_a_word() {
        assert!(is_right("391", "391"));
        assert!(is_right("The answer is 391.", "391"));
        assert!(!is_right("3910", "391"));
        assert!(is_right("Tokyo", "tokyo"));
        assert!(is_right("CO2", "carbon dioxide|co2"));
        assert!(is_right("Shelf F.", "f"));
        assert!(!is_right("Fifty", "f"));
        assert!(!is_right("<think>391</think>392", "391"), "the reasoning doesn't count");
        assert!(!is_right("", "391"));
    }

    #[test]
    fn a_question_asks_for_a_short_reply_at_temperature_0() {
        let b = body("m", "q");
        assert_eq!(b["temperature"], 0);
        assert_eq!(b["max_tokens"], REPLY_TOKENS);
        assert!(b.get("stream").is_none());
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], false);
    }
}
