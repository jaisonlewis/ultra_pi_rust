//! usdb.animux.de + usdb.eu chart fetcher — login, search, download
//! .txt drops.
//!
//! usdb.animux.de hosts the big community UltraStar txt collection.
//! Its search is behind a login wall, so fetching needs a FREE account
//! (https://usdb.animux.de) — credentials come from the
//! `UPS_USDB_USER`/`UPS_USDB_PASS` env vars, `<library>/usdb.yaml`,
//! or `data/config.yaml` beside the exe (a `usdb:` block or bare
//! `user:`/`pass:` keys). usdb.eu is the newer site — separate login
//! (`UPS_USDB_EU_USER`/`UPS_USDB_EU_PASS` or `eu_user:`/`eu_pass:` in
//! the same usdb block); animux is tried first, eu is the fallback.
//!
//! A hit lands in `<library>/chart-library/` where the normal import
//! path CTC-aligns its words to the actual media — the chart's own
//! studio-MP3 timing is never trusted.
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const BASE: &str = "https://usdb.animux.de/index.php";
const EU: &str = "https://usdb.eu";

fn cred_files(library: &Path) -> Vec<PathBuf> {
    let mut cands = vec![library.join("usdb.yaml")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.push(d.join("data").join("config.yaml"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("data").join("config.yaml"));
    }
    cands
}

fn creds(library: &Path) -> Option<(String, String)> {
    if let (Ok(u), Ok(p)) = (std::env::var("UPS_USDB_USER"),
                             std::env::var("UPS_USDB_PASS")) {
        return Some((u, p));
    }
    cred_files(library).iter()
        .find_map(|c| read_yaml_creds(c, &["user"], &["pass"]))
}

fn eu_creds(library: &Path) -> Option<(String, String)> {
    if let (Ok(u), Ok(p)) = (std::env::var("UPS_USDB_EU_USER"),
                             std::env::var("UPS_USDB_EU_PASS")) {
        return Some((u, p));
    }
    cred_files(library).iter()
        .find_map(|c| read_yaml_creds(
            c, &["eu_user", "user_eu"], &["eu_pass", "pass_eu"]))
}

fn read_yaml_creds(path: &Path, user_keys: &[&str],
                   pass_keys: &[&str]) -> Option<(String, String)> {
    // minimal parse — keys under a `usdb:` block, or bare top-level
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
        if v.is_empty() || !(in_usdb || !indented) {
            continue;
        }
        if user_keys.contains(&k.trim()) {
            user = Some(v.to_string());
        }
        if pass_keys.contains(&k.trim()) {
            pass = Some(v.to_string());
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

// ------------------------------------------------------------------
// usdb.eu — the newer usdb site. JSON autocomplete search, then an
// `archief` cookie + ~22s server countdown produces a zip of chart
// txts. The autocomplete item id is an asset id — the real song id
// only appears on the song page's `/download/N` link.

static EU_SESS: Mutex<Option<Option<reqwest::blocking::Client>>> =
    Mutex::new(None);

fn eu_session(library: &Path) -> Option<reqwest::blocking::Client> {
    let mut g = EU_SESS.lock().ok()?;
    if let Some(s) = &*g {
        return s.clone();
    }
    let (u, p) = eu_creds(library)?;
    let http = reqwest::blocking::Client::builder()
        .cookie_store(true)
        .timeout(Duration::from_secs(30))
        .user_agent("ultrapistar-prep/1.0")
        .build()
        .ok()?;
    let ok = http.post(format!("{EU}/signin"))
        .form(&[("actie", "inloggen"), ("mailadres", u.as_str()),
                ("wachtwoord", p.as_str()), ("onthoudme", "true"),
                ("botcheck", "false")])
        .send()
        .and_then(|_| http.get(format!("{EU}/"))
            .send().and_then(|r| r.text()))
        .map(|t| t.contains("signoff"))
        .unwrap_or(false);
    let s = if ok { Some(http) } else { None };
    *g = Some(s.clone());
    s
}

struct Row {
    id: String,
    artist: String,
    title: String,
    /// eu only — the song-page link; its id is an asset id, the real
    /// song id sits in the page's `/download/N` anchor
    href: String,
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
                            title: title.to_string(),
                            href: String::new() });
        }
    }
    rows
}

/// eu autocomplete POST — `actie=zoek` returns
/// `{secties:{..:{content:[{id,label:'Title - Artist',href}]}}}`.
/// The label's last " - " splits title from artist.
fn eu_search(http: &reqwest::blocking::Client, query: &str) -> Vec<Row> {
    let Ok(doc) = http.post(format!("{EU}/search"))
        .header("X-Requested-With", "XMLHttpRequest")
        .form(&[("actie", "zoek"), ("q", query)])
        .send().and_then(|r| r.json::<serde_json::Value>()) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let Some(sects) = doc["secties"].as_object() else {
        return rows;    // [] = no hits
    };
    for sect in sects.values() {
        for item in sect["content"].as_array().into_iter().flatten() {
            let label = item["label"].as_str().unwrap_or("");
            let Some((title, artist)) = label.rsplit_once(" - ")
            else { continue };
            rows.push(Row {
                id: String::new(),
                href: item["href"].as_str().unwrap_or("").to_string(),
                artist: artist.trim().to_string(),
                title: title.trim().to_string(),
            });
        }
    }
    rows
}

/// eu song page → its `/download/N` id (what the archief zip wants).
fn eu_song_id(http: &reqwest::blocking::Client, href: &str)
        -> Option<String> {
    if href.is_empty() {
        return None;
    }
    let url = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_string()
    };
    let txt = http.get(url).send().and_then(|r| r.text()).ok()?;
    let i = txt.find("/download/")? + 10;
    let id: String = txt[i..].chars()
        .take_while(|c| c.is_ascii_digit()).collect();
    (!id.is_empty()).then_some(id)
}

/// eu archief-cookie zip download → the first `<sid>/*.txt` entry.
/// POST registers the wanted ids, ~22s later GET returns the zip.
fn eu_download(http: &reqwest::blocking::Client, id: &str)
        -> Option<String> {
    let cookie = format!("archief=[\"{id}\"]");
    let url = format!("{EU}/download");
    http.post(&url)
        .header("X-Requested-With", "XMLHttpRequest")
        .header(reqwest::header::COOKIE, &cookie)
        .body("")
        .send().ok()?;
    std::thread::sleep(Duration::from_secs(22));
    let bytes = http.get(&url)
        .header(reqwest::header::COOKIE, &cookie)
        .send().and_then(|r| r.bytes()).ok()?;
    let mut zip = zip::ZipArchive::new(
        std::io::Cursor::new(bytes)).ok()?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).ok()?;
        let Ok(name) = f.name().map(|n| n.into_owned())
        else { continue };
        if !name.to_lowercase().ends_with(".txt")
                || !name.contains('/') {
            continue;
        }
        let mut txt = String::new();
        use std::io::Read as _;
        if f.read_to_string(&mut txt).is_ok() {
            return Some(txt);
        }
    }
    None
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

/// `#ARTIST:`/`#TITLE:` header value from a chart txt.
fn hdr_val<'a>(txt: &'a str, key: &str) -> Option<&'a str> {
    for line in txt.lines() {
        let t = line.trim();
        if t.len() > key.len() + 2
            && t[..key.len() + 2].eq_ignore_ascii_case(
                &format!("#{key}:")) {
            return Some(t[key.len() + 2..].trim());
        }
    }
    None
}

/// Reject a download whose own headers are a different song — a
/// search hit can still resolve to the wrong chart id (the East 17
/// wrong-song class this was added for).
fn hdr_ok(txt: &str, artist: &str, title: &str) -> bool {
    let (Some(ha), Some(ht)) = (hdr_val(txt, "ARTIST"),
                                hdr_val(txt, "TITLE"))
    else {
        return false;
    };
    let (na, nt, na_h, nt_h) =
        (norm(artist), norm(title), norm(ha), norm(ht));
    if !nt.is_empty() && nt_h != nt {
        return false;
    }
    if na.is_empty() || na_h.is_empty() {
        return true;
    }
    if na.contains(&na_h) || na_h.contains(&na) {
        return true;
    }
    artist.split_whitespace()
        .filter(|w| w.chars().count() > 3)
        .any(|w| ha.to_lowercase().contains(&w.to_lowercase()))
}

fn write_drop(library: &Path, artist: &str, title: &str, txt: &str)
        -> Option<PathBuf> {
    let lib = library.join("chart-library");
    std::fs::create_dir_all(&lib).ok()?;
    let out = lib.join(format!("{artist} - {title}.txt"));
    std::fs::write(&out, txt).ok()?;
    Some(out)
}

/// usdb.eu fallback — search → song page → archief zip → validated txt.
fn eu_fetch(library: &Path, artist: &str, title: &str)
        -> Option<PathBuf> {
    let http = eu_session(library)?;
    let mut rows = eu_search(&http, title);
    if rows.is_empty() {
        rows = eu_search(&http,
                         format!("{artist} {title}").trim());
    }
    let hit = pick(&rows, artist, title)?;
    let sid = eu_song_id(&http, &hit.href)?;
    let txt = eu_download(&http, &sid)?;
    if !txt.to_uppercase().contains("#TITLE")
        || !hdr_ok(&txt, &hit.artist, &hit.title) {
        return None;
    }
    write_drop(library, &hit.artist, &hit.title, &txt)
}

/// Search USDB for this song and drop the .txt into
/// `<library>/chart-library/` — returns the path on a hit.
/// animux first (bigger catalog), usdb.eu fallback. Both enforce a
/// ~20s wait per download, so this is slow by design.
/// Never raises: no creds / no match / network trouble → None.
pub fn fetch_drop(library: &Path, artist: &str, title: &str)
        -> Option<PathBuf> {
    if title.trim().is_empty() {
        return None;
    }
    if let Some(http) = session(library) {
        let mut rows = search(&http, artist, title);
        if rows.is_empty() {
            rows = search(&http, "", title);
        }
        if let Some(hit) = pick(&rows, artist, title) {
            if let Some(txt) = download(&http, &hit.id) {
                if txt.to_uppercase().contains("#TITLE")
                    && hdr_ok(&txt, &hit.artist, &hit.title) {
                    return write_drop(library, &hit.artist,
                                      &hit.title, &txt);
                }
            }
        }
    }
    eu_fetch(library, artist, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_gate() {
        let txt = "#ARTIST:Billie Eilish\n#TITLE:Bad Guy\n:0 1 0 w\n";
        assert!(hdr_ok(txt, "Billie Eilish", "Bad Guy"));
        // wrong song in the file → reject (East 17 class)
        assert!(!hdr_ok(txt, "East 17", "Stay Another Day"));
        // missing headers → reject
        assert!(!hdr_ok(":0 1 0 no headers\n", "A", "T"));
        // artist containment either way
        let t2 = "#ARTIST:Go-Go's\n#TITLE:Our Lips Are Sealed\n";
        assert!(hdr_ok(t2, "The Go-Go's", "Our Lips Are Sealed"));
    }

    #[test]
    #[ignore = "needs UPS_USDB_EU_USER/_PASS + network — \
                run with --ignored"]
    fn eu_roundtrip() {
        let lib = std::env::temp_dir().join("ups-eu-test");
        std::fs::create_dir_all(&lib).unwrap();
        if eu_creds(&lib).is_none() {
            eprintln!("no eu creds configured — skipping");
            return;
        }
        // usdb.eu itself 503s sometimes — treat an absent session as
        // "can't verify right now", not a regression
        let Some(http) = eu_session(&lib) else {
            eprintln!("eu session unavailable (site down or creds) —                        skipping");
            return;
        };
        let rows = eu_search(&http, "Bad Guy");
        let hit = pick(&rows, "Billie Eilish", "Bad Guy");
        assert!(hit.is_some(), "eu search missed a known song");
        let p = eu_fetch(&lib, "Billie Eilish", "Bad Guy");
        assert!(p.is_some(), "eu_fetch returned None");
        let txt = std::fs::read_to_string(p.unwrap()).unwrap();
        assert!(txt.to_uppercase().contains("#TITLE"));
        let _ = std::fs::remove_dir_all(&lib);
    }
}
