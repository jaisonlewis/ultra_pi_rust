# Ultra Pi Star (Rust) — agent notes

## Pi access

- `ssh ups-pi` — ssh config entry: `jaison@192.150.2.244`, key `id_ups_pi`
  (mDNS name `utra-pi-star.local` if DHCP moves the IP). The login user is
  **`jaison`**, not `pi`.
- Rust checkout on the Pi: `~/ups-rust`; binary
  `~/ups-rust/target/release/ups-app`.
- App runs as systemd **user** service `ups-app` (`--tv`), env
  `UPS_HWACCEL=drm`, `UPS_RENDER_RES=720`,
  `WAYLAND_DISPLAY=wayland-0`. Restart: `systemctl --user restart ups-app`.
- Logs go to the **system** journal (`journalctl -b | grep tv:`), not the
  user journal — `journalctl --user` shows nothing.
- Deploy: `ssh ups-pi 'cd ~/ups-rust && git pull --ff-only &&
  cargo build --release -p ups-app'`, then restart the service.
- Library root: `/media/jaison/ULTRAPISTAR/ultrapistar` (USB stick).
- `scripts/pi-display.sh` installs the labwc fullscreen windowRule +
  preferred-mode autostart. Output runs at the panel's EDID preferred
  mode — the app renders 720p and the compositor stretches it. Do NOT
  force a non-native output mode; some panels zoom/overscan it badly.
- HTTP API on `:5000`; `/api/queue` lists `now_playing`.
- fail2ban bans aggressive key sweeps — if ssh suddenly refuses at TCP
  level, `sudo fail2ban-client unban --all` on the Pi console.

## usdb.rs

- `fetch_drop` chains **animux → usdb.eu**: animux needs
  `UPS_USDB_USER`/`UPS_USDB_PASS` (`usdb:` block `user:`/`pass:`);
  eu needs `UPS_USDB_EU_USER`/`UPS_USDB_EU_PASS` (`eu_user:`/`eu_pass:`
  in the same block). Both also read `<library>/usdb.yaml` and
  `data/config.yaml` (exe-dir, then cwd).
- eu protocol: POST `/signin` (`actie=inloggen`), POST `/search`
  (`actie=zoek`, XHR) → the autocomplete id is an **asset** id — the
  real song id comes from the song page's `/download/N` link — then
  POST `/download` with `archief=["id"]` cookie, ~22s wait, GET the
  same URL → zip of `<sid>/*.txt`.
- `hdr_ok` validates `#ARTIST`/`#TITLE` on every download (both
  backends) — a search hit can resolve to the wrong chart.
- `usdb.eu` returns Varnish 503 during outages — `eu_session` fails
  and the fetch falls through cleanly.
- Live test: `cargo test -p ups-prep eu_roundtrip -- --ignored`
  (needs env creds + the site up).

## ups-prep self-healing

- Separation: spleeter int8 first, **htdemucs** (`python -m demucs` or a
  `demucs` binary, probed once per process) is the automatic fallback —
  fires when spleeter fails outright, and again post-ASR/alignment when
  a present stem transcribes to <12 words (the dead-stem signature).
  cuda first, cpu retry — cpu htdemucs is slow.
- USDB drops that won't align trigger `usdb_video_retry`: the drop's
  `#VIDEO:v=`/`a=` header is fetched, demucs-separated, re-aligned;
  on lock the media is overwritten with the charter's video.
- CTC acceptance: >=35% heard normally; `usdb`/`yt-captions` sources
  pass at >=20% when >=50% of lines carry monotonic anchors
  (`anchors_consistent`).
- All of it is wired into `prep()`, `--chart` imports, `batch_one`,
  and `run_batch`'s imported-chart branch. `--no-separate` disables
  the stem rescue.

## Cue / suggestions / genre (ups-app)

- `POST /api/cue {url, name?}` — single YouTube video → yt-dlp download
  into `<root>/<Artist> - <Title>/yt-<id>.mp4` (folder scan picks it
  up as provider=youtube) → rescan → auto-queue. Re-cueing an
  existing `source_id` skips the download. Needs `yt-dlp` on PATH —
  same requirement as `/api/playlist`; uses
  `--extractor-args youtube:player_client=android`. Progress rides
  `cue:progress`/`cue:done`/`cue:error` socket events. There is no
  prep pipeline in ups-app — "cue" IS the raw play.
- Genre: `State.genres` persists in `ups-state.json` keyed by
  `genre::key(artist,title)` (cleaned lowercase). iTunes
  `primaryGenreName` via reqwest; `"-"` = looked up, no match.
  `genre::ensure` fires on queue + for played songs from
  `/api/suggestions`; `genre::backfill` walks the catalog at ~1.2s
  from main() with exponential offline backoff.
- `GET /api/suggestions` — excludes songs played since boot
  (`history.played_at >= boot_time`) and queued/playing; ranks by
  genre overlap with tonight's plays, hash-shuffled otherwise.
  Phone UI: Suggested tab + Cue form (search tab).

## House rules

- No attribution trailers (`Co-Authored-By`, `Generated with`) in commits.
- Project is GPL-3.0; port inventory in `NOTICE.md`.
