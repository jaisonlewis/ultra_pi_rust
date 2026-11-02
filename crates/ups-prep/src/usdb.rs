//! usdb.animux.de chart fetcher — login, search, download .txt drops.
//!
//! usdb.animux.de hosts the big community UltraStar txt collection.
//! Its search is behind a login wall, so fetching needs a FREE account
//! (https://usdb.animux.de) — credentials come from the
//! `UPS_USDB_USER`/`UPS_USDB_PASS` env vars, `<library>/usdb.yaml`,
//! or `data/config.yaml` beside the exe (a `usdb:` block or bare
//! `user:`/`pass:` keys).
//!
//! A hit lands in `<library>/chart-library/` where the normal import
//! path CTC-aligns its words to the actual media — the chart's own
//! studio-MP3 timing is never trusted.
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const BASE: &str = "https://usdb.animux.de/index.php";

fn creds(library: &Path) -> Option<(String, String)> {
    if let (Ok(u), Ok(p)) = (std::env::var("UPS_USDB_USER"),
                             std::env::var("UPS_USDB_PASS")) {
        return Some((u, p));
    }
    let mut cands = vec![library.join("usdb.yaml")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.push(d.join("data").join("config.yaml"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("data").join("config.yaml"));
    }
    for cfg in cands {
        if let Some(c) = read_yaml_creds(&cfg) {
            return Some(c);
        }
    }
    None
}

fn read_yaml_creds(path: &Path) -> Option<(String, String)> {
    // minimal parse — `usdb:` block or bare `user:`/`pass:` keys
    let txt = std::fs::read_to_string(path).ok()?;
    let (mut user, mut pass) = (None, None);
    let mut in_usdb = false;
    for line in txt.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        if t.starts_with("usdb:") {
            in_usdb = true;
            continue;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if !indented && !t.starts_with("usdb:") && in_usdb {
            in_usdb = false;
        }
        let Some((k, v)) = t.split_once(':') else { continue };
        let v = v.trim().trim_matches('"').trim_matches('\'');
        match (k.trim(), in_usdb || !indented) {
            ("user", true) if !v.is_empty() => user = Some(v.to_string()),
            ("pass", true) if !v.is_empty() => pass = Some(v.to_string()),
            _ => {}
        }
    }
    Some((user?, pass?))
}

static SESS: Mutex<Option<Option<reqwest::blocking::Client>>> =
    Mutex::new(None);

fn session(library: &Path) -> Option<reqwest::blocking::Client> {
    let mut g = SESS.lock().ok()?;
    if let Some(s) = &*g {
        return s.clone();
    }
    let (u, p) = creds(library)?;
    let http = reqwest::blocking::Client::builder()
        .cookie_store(true)
        .timeout(Duration::from_secs(30))
        .user_agent("ultrapistar-prep/1.0")
        .build()
        .ok()?;
    let ok = http
        .post(BASE)
        .query(&[("link", "login")])
        .form(&[("user", u.as_str()), ("pass", p.as_str()),
                ("login", "Login")])
        .send()
        .and_then(|r| r.text())
        .map(|t| t.to_lowercase().contains("logout"))
        .unwrap_or(false);
    let s = if ok { Some(http) } else { None };
    *g = Some(s.clone());
    s
}

struct Row {
    id: String,
    artist: String,
    title: String,
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    html_unescape(out.trim())
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
        .replace("&quot;", "\"").replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase()).collect()
}

fn search(http: &reqwest::blocking::Client, artist: &str, title: &str)
        -> Vec<Row> {
    let Ok(txt) = http.get(BASE)
        .query(&[("link", "list"), ("order", "title"),
                 ("udir", "asc"), ("limit", "50"),
                 ("interpret", artist), ("title", title),
                 ("details", "1")])
        .send().and_then(|r| r.text()) else {
        return Vec::new();
    };
    // rows: <tr class="list_trX" data-songid="N"> <td>Artist</td>
    //       <td><a href="?link=detail&id=N">Title</td>
    let mut rows = Vec::new();
    let mut rest = txt.as_str();
    while let Some(i) = rest.find("data-songid=\"") {
        rest = &rest[i + 13..];
        let Some(end) = rest.find('"') else { break };
        let id = rest[..end].to_string();
        let Some(tr_end) = rest.find("</tr>") else { break };
        let row_html = &rest[..tr_end];
        rest = &rest[tr_end..];
        let mut tds = row_html.split("</td>");
        let artist = strip_tags(tds.next().unwrap_or("")
            .rsplit_once('>').map(|x| x.1).unwrap_or(""));
        let title_td = tds.next().unwrap_or("");
        let title = strip_tags(
            title_td.rsplit_once('>').map(|x| x.1).unwrap_or(title_td));
        if !title.is_empty() {
            rows.push(Row { id, artist: artist.to_string(),
                            title: title.to_string() });
        }
    }
    rows
}

fn pick<'a>(rows: &'a [Row], artist: &str, title: &str) -> Option<&'a Row> {
    let (na, nt) = (norm(artist), norm(title));
    for r in rows {
        if norm(&r.artist) == na && norm(&r.title) == nt {
            return Some(r);
        }
    }
    for r in rows {
        if norm(&r.title) != nt {
            continue;
        }
        let ra = norm(&r.artist);
        if na.is_empty() || ra.is_empty()
            || na.contains(&ra) || ra.contains(&na) {
            return Some(r);
        }
        let shared = artist.split_whitespace()
            .filter(|w| w.len() > 3)
            .any(|w| r.artist.to_lowercase()
                    .contains(&w.to_lowercase()));
        if shared {
            return Some(r);
        }
    }
    None
}

fn download(http: &reqwest::blocking::Client, id: &str) -> Option<String> {
    let page = http.get(BASE)
        .query(&[("link", "gettxt"), ("id", id)])
        .send().and_then(|r| r.text()).ok()?;
    let wait = page.find("var sec")
        .and_then(|i| page[i..].find('=').map(|j| i + j + 1))
        .and_then(|i| page[i..].trim_start()
                  .split(|c: char| !c.is_ascii_digit()).next()
                  .and_then(|d| d.parse::<u64>().ok()))
        .unwrap_or(24);
    std::thread::sleep(Duration::from_secs(wait + 1));
    let txt = http.post(BASE)
        .query(&[("link", "gettxt"), ("id", id)])
        .form(&[("wd", "1"), ("submit", "Submit")])
        .send().and_then(|r| r.text()).ok()?;
    let i = txt.find("<textarea")?;
    let j = txt[i..].find('>')? + i + 1;
    let k = txt[j..].find("</textarea>")? + j;
    Some(html_unescape(txt[j..k].trim()))
}

/// Search USDB for this song and drop the .txt into
/// `<library>/chart-library/` — returns the path on a hit.
/// USDB enforces a ~24s wait per download, so this is slow by design.
/// Never raises: no creds / no match / network trouble → None.
pub fn fetch_drop(library: &Path, artist: &str, title: &str)
        -> Option<PathBuf> {
    if title.trim().is_empty() {
        return None;
    }
    let http = session(library)?;
    let mut rows = search(&http, artist, title);
    if rows.is_empty() {
        rows = search(&http, "", title);
    }
    let hit = pick(&rows, artist, title)?;
    let txt = download(&http, &hit.id)?;
    if !txt.to_uppercase().contains("#TITLE") {
        return None;
    }
    let lib = library.join("chart-library");
    std::fs::create_dir_all(&lib).ok()?;
    let out = lib.join(format!("{} - {}.txt", hit.artist, hit.title));
    std::fs::write(&out, txt).ok()?;
    Some(out)
}
