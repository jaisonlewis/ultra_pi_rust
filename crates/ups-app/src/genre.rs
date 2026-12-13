//! Song genre lookup (iTunes `primaryGenreName`) + lazy backfill —
//! port of the Python app's ultrapistar/genre.py. Genre powers the
//! phone's Suggested tab: picks weighted toward the genres already
//! sung since boot.
//!
//! Cached in `ups-state.json` (`State.genres`), keyed by `key()`:
//!
//!   absent  never looked up (or the last lookup couldn't reach net)
//!   "-"     looked up, no confident iTunes match — don't retry
//!   else    the iTunes primary genre name
//!
//! `ensure` covers queued/played songs on demand; `backfill` walks the
//! catalog serially at low rate from main(). Both degrade silently —
//! genre is nice-to-have, never worth breaking playback over.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;

use crate::sock::App;

const NO_MATCH: &str = "-";
const LOOKUP_DELAY: Duration = Duration::from_millis(1200);

fn http() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new)
}

/// Python artwork._clean port: drop parenthesized groups that START
/// with karaoke-ish keywords (karaoke/cover/version/instrumental/
/// lyric*/official/hd/4k), lowercase, non-alnum -> space, collapse.
fn clean(s: &str) -> String {
    const KILL: [&str; 8] = [
        "karaoke", "cover", "version", "instrumental", "lyric",
        "official", "hd", "4k",
    ];
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '(' || c == '[' {
            let close = if c == '(' { ')' } else { ']' };
            let mut j = i + 1;
            while j < chars.len() && chars[j] != close {
                j += 1;
            }
            let inner: String =
                chars[i + 1..j.min(chars.len())].iter().collect();
            let inner_l = inner.trim_start().to_lowercase();
            let drop_group = KILL.iter().any(|k| {
                inner_l.starts_with(*k)
                    && inner_l[k.len()..]
                        .chars()
                        .next()
                        .map(|d| !d.is_alphanumeric())
                        .unwrap_or(true)
            });
            if drop_group {
                i = (j + 1).min(chars.len());
                out.push(' ');
                continue;
            }
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else {
            out.push(' ');
        }
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cache key for an artist/title pair — survives folder renames and
/// multi-version songs sharing metadata.
pub fn key(artist: &str, title: &str) -> String {
    format!("{}|{}", clean(artist), clean(title))
}

/// iTunes search -> primary genre. Ok(Some) = confident match,
/// Ok(None) = iTunes answered but nothing matched, Err = request
/// itself failed (offline/DNS/timeout) — caller leaves the cache
/// empty so a later pass retries.
async fn lookup(artist: &str, title: &str) -> Result<Option<String>, ()> {
    let q = format!("{} {}", clean(artist), clean(title));
    let q = q.trim();
    if q.is_empty() {
        return Ok(None);
    }
    let url = format!(
        "https://itunes.apple.com/search?term={}&entity=song&limit=5",
        urlencoding(q)
    );
    let resp = http()
        .get(&url)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|_| ())?;
    let data: Value = resp.json().await.map_err(|_| ())?;
    let want_a = clean(artist);
    let want_t = clean(title);
    let mut best: Option<(i64, &Value)> = None;
    if let Some(results) = data["results"].as_array() {
        for item in results {
            let got_a = clean(item["artistName"].as_str().unwrap_or(""));
            let got_t = clean(item["trackName"].as_str().unwrap_or(""));
            // Python: want_t in got_t or got_t in want_t — Rust
            // contains("") is true like Python's `"" in s`, so the
            // empty-string edge cases match for free.
            let score = (got_a == want_a) as i64
                + (got_t.contains(&want_t) || want_t.contains(&got_t))
                    as i64;
            if score > 0 && best.map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, item));
            }
        }
    }
    let Some((_, item)) = best else { return Ok(None) };
    let genre = item["primaryGenreName"]
        .as_str()
        .filter(|g| !g.is_empty())
        .map(|g| g.to_string())
        .or_else(|| {
            item["genres"]
                .as_array()
                .and_then(|g| g.first())
                .and_then(|g| g.as_str())
                .filter(|g| !g.is_empty())
                .map(|g| g.to_string())
        });
    Ok(genre)
}

/// Minimal percent-encoding for the query (spaces, unicode).
fn urlencoding(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9'
            | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

static INFLIGHT: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));


/// One background lookup per artist/title; no-op once the genre is
/// known. Called when a song is queued and for tonight's plays from
/// /api/suggestions — the boot `backfill` covers the rest.
pub fn ensure(app: &Arc<App>, artist: String, title: String) {
    let st = &app.st;
    if !st.genre_of(&artist, &title).is_empty() {
        return;
    }
    let k = key(&artist, &title);
    {
        let mut inf = INFLIGHT.lock().unwrap();
        if !inf.insert(k.clone()) {
            return;
        }
    }
    let app2 = app.clone();
    tokio::spawn(async move {
        let found = lookup(&artist, &title).await;
        if let Ok(g) = found {
            let g = g.unwrap_or_else(|| NO_MATCH.to_string());
            app2.st.set_genre(&artist, &title, &g);
        }
        INFLIGHT.lock().unwrap().remove(&k);
    });
}

/// Serial low-rate filler — walks the catalog once, then re-checks
/// every 5 min for new songs. Network failures back off exponentially
/// (30s * fails, cap 10min) so an offline Pi doesn't spin.
pub async fn backfill(app: Arc<App>) {
    let mut fails = 0u32;
    loop {
        let missing: Vec<(String, String)> = {
            let entries = app.st.entries.read().unwrap();
            entries
                .iter()
                .filter(|e| {
                    app.st.genre_of(&e.artist, &e.title).is_empty()
                })
                .map(|e| (e.artist.clone(), e.title.clone()))
                .collect()
        };
        if missing.is_empty() {
            tokio::time::sleep(Duration::from_secs(300)).await;
            continue;
        }
        let mut batch_failed = false;
        for (artist, title) in missing.into_iter().take(25) {
            match lookup(&artist, &title).await {
                Ok(g) => {
                    fails = 0;
                    let g = g.unwrap_or_else(|| NO_MATCH.to_string());
                    app.st.set_genre(&artist, &title, &g);
                }
                Err(()) => {
                    batch_failed = true;
                    break;
                }
            }
            tokio::time::sleep(LOOKUP_DELAY).await;
        }
        if batch_failed {
            fails += 1;
            let wait = Duration::from_secs(
                (30u64 * fails as u64).min(600),
            );
            eprintln!("genre: lookup failing — retry in {}s", wait.as_secs());
            tokio::time::sleep(wait).await;
        }
    }
}
