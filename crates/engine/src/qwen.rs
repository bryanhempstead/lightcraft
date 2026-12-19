//! The local Qwen (Ollama on this Mac) as the AI search's helper: it can't see photos here, so it rewrites what was
//! typed into pictures-in-words that the CLIP search model can match ("first kiss" → a couple kissing at an altar …).
//! No Ollama, no model or a slow answer: `None`, and the search stays as typed.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MODEL: &str = "qwen4-35b-abliterated";
/// The most other wordings asked for.
const MAX_WORDINGS: usize = 4;

/// Up to four descriptions of what a photo matching `query` shows. Blocks (the model may have to load): call it from a
/// thread.
pub fn looks_like(query: &str) -> Option<Vec<String>> {
    let prompt = format!(
        "A photographer searches their photos (mostly weddings) for: {query:?}\n\
         Write {MAX_WORDINGS} short descriptions of what a matching photo visibly shows, one per line, each starting \
         \"a photo of\". No numbering, nothing else."
    );
    let body = serde_json::json!({
        "model": MODEL, "prompt": prompt, "stream": false, "think": false, "keep_alive": "5m",
        "options": {"temperature": 0, "num_predict": 200},
    })
    .to_string();
    let addr = SocketAddr::from(([127, 0, 0, 1], 11434));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(120))).ok()?;
    // HTTP/1.0: the answer comes whole, not in chunks
    let request = format!("POST /api/generate HTTP/1.0\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    stream.write_all(request.as_bytes()).ok()?;
    let mut answer = String::new();
    stream.take(1 << 20).read_to_string(&mut answer).ok()?;
    let (head, json) = answer.split_once("\r\n\r\n")?;
    if head.split_whitespace().nth(1) != Some("200") {
        return None;
    }
    let text = serde_json::from_str::<serde_json::Value>(json).ok()?.get("response")?.as_str()?.to_string();
    let out = wordings(&text);
    (!out.is_empty()).then_some(out)
}

/// The lines of an answer that are descriptions.
fn wordings(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', ' ']).trim())
        .filter(|l| l.to_lowercase().starts_with("a photo of") && l.len() < 200)
        .take(MAX_WORDINGS)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_descriptions_of_an_answer_are_kept() {
        let said = "Sure:\n- a photo of a couple kissing\n\na photo of an altar kiss\nthanks";
        assert_eq!(super::wordings(said), ["a photo of a couple kissing", "a photo of an altar kiss"]);
    }
}
