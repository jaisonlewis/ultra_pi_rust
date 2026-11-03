# Ultra Pi Star — Rust

Rust port of the Ultra Pi Star karaoke engine. Same library format,
same charts, same scoring — a `.upsong` / `artist/title/` library
prepared by the Python prep station works here unchanged, and this
crate is the intended core for native frontends.

## Workspace

```
crates/
  ups-core/   engine library — no I/O beyond file reads, no deps but serde
  ups-cli/    command-line tool (scan / audit / info)
  ups-play/   terminal karaoke — plays the instrumental via symphonia,
              mic pitch via cpal, live scoring + lyric lines on stdout
  ups-app/    axum + socketioxide server — drop-in for the Python app,
              serves web/ verbatim; --tv embeds the native renderer
  ups-tv/     native framebuffer renderer — minifb window, ffmpeg-piped
              video, fontdue text, pitch lane + lyrics + scoring + fx,
              no GPU/DOM/browser (~160 MB on the Pi incl. server)
```

`ups-core` is a faithful port of the Python reference:

| module | ports | contents |
|---|---|---|
| `chart`   | `ultrapistar/charts.py`    | UltraStar `.txt` importer, native `.upsong` v2, line/phrase grouping |
| `scoring` | `ultrapistar/scoring.py`   | WorldParty `UNote.pas` scoring: beat map, tolerance, golden/line bonus, streaks |
| `pitch`   | `ultrapistar/pitch.py`     | `TCaptureBuffer` autocorrelation detector, C2..A5 |
| `layout`  | `ultrapistar/mediastore.py`| `artist_slug/title_slug/` naming — byte-identical to Python |
| `catalog` | station `manifest.json` + Switch folder scan | library discovery |

## CLI

```
ups scan  <library root>     list songs (manifest first, folders fallback)
ups audit <library root>     completeness: media/inst/vocals/analysis/chart/art
ups info  <file.upsong>      chart summary + perfect-run score check
```

## Status

Working today: chart loading (both formats), the full scoring engine
(verified numerically identical to the Python port on real charts),
pitch detection math, manifest + folder library discovery, audit —
`ups-play` terminal karaoke — and:

- `ups-app` — the party server: REST + socket.io contract the existing
  `web/` frontend consumes unchanged (phone remote, host controls,
  mic volume/mix, queue, search, scores), `ups-state.json` recovery,
  PipeWire mic→speaker monitor on PipeWire systems. Real mic-delay
  calibration (matched-filter click correlation, persisted and
  applied to scoring), and per-entry sync offsets invalidate
  automatically when a chart file changes — recharted songs can't
  inherit stale nudges.
- `ups-tv` — the native screen: ffmpeg-decoded video + karaoke lyrics,
  pitch lane, sung-tone trail, hit sparks, rating pops, eased score,
  streak badges, results confetti, animated idle. `--tv` runs it
  inside `ups-app`; `ups-tv <root> <search>` plays one song standalone.

- `ups-prep` — the prep station: YouTube URL or local file →
  normalized media, vocal-cut `.inst.mp4`, vocal stem, artwork,
  analysis sidecar, and a `.upsong` chart — imported + chroma-aligned
  when you supply one, or *generated from scratch* by **CTC forced
  alignment** (the lyric text is Viterbi-aligned against the vocal
  stem's acoustic-model posteriors — no dependence on how badly ASR
  would transcribe singing) plus RMVPE pitch. Self-healing: Spleeter
  failures and "dead" stems (separation ate the lead vocal) are
  rescued by htdemucs automatically; a USDB drop is fetched for every
  song (animux → usdb.eu), and when the imported chart won't lock to
  your video, the charter's own `#VIDEO:` YouTube ref is downloaded
  and tried before giving up. Straight into a stick folder the
  player scans.

Not yet: duet per-mic routing, autosync (station charts are
GAP-corrected so plain GAP works).

## Prepping songs (ups-prep)

```
ups-prep <youtube-url | media-file> --library <stick root> [opts]
  --models DIR     model dir (default ./models, $UPS_MODELS_DIR)
  --chart FILE     import a USDB .txt or .upsong chart (auto-aligned
                   to the media via chroma cross-correlation, baked to
                   absolute media-ms)
  --artist / --title   metadata overrides
  --guide F        guide-vocal level in the karaoke mix (default .15)
  --no-separate    skip the vocal cut

ups-prep batch --library <root>   re-chart a whole library: walks
  every song, regenerates .upsongs that were machine-generated
  (or missing), and leaves imported/human charts untouched.
  Charts already made by the aligner (source.lyrics "ctc-*") skip
  automatically, so interrupted sweeps resume; --force redoes them.
  --shard N --shards M partitions the library for parallel workers.
  Fetched lyric records cache to <stem>.lyrics.json so re-runs skip
  the provider HTTP fan-out.
```

USDB is consulted automatically on every prep — a matching drop in
`charts/`/`chart-library/` is used first, then fetched from
usdb.animux.de (creds `UPS_USDB_USER`/`UPS_USDB_PASS` or a usdb yaml
block) with usdb.eu as the second backend (`UPS_USDB_EU_USER`/
`UPS_USDB_EU_PASS` or `eu_user:`/`eu_pass:`). Downloaded drops are
header-validated against the requested artist/title, and their
`#VIDEO:` header powers the version-mismatch retry.

```
ups-prep models [--models ./models]   # ~900 MB total
# or the "Download models" button in the GUI

ups-prep --gui                    native window form (song URL/file,
                                  library + models pickers, batch
                                  button, live log) — needs a build
                                  with --features gui
```

GUI build (Windows/Mac/Linux desktop — not needed on the Pi):

```
cargo build --release -p ups-prep --features gui
# then: ups-prep --gui, or double-click the exe (no args = window)
```

Produces `Library/Artist - Title/<media>` + `.inst.mp4` + `.vocals.wav`
+ `.upsong` + `.jpg` + `.analysis.json` — the same layout the Python
pipeline writes, so folders are portable between prep stations.

External tools (all cross-platform): `ffmpeg`, `ffprobe`, `yt-dlp`.
The ML stages use external sherpa-onnx binaries plus ONNX models —
no Python or ML-framework installs required (the optional htdemucs
rescue path uses `python -m demucs` when a Python install is around,
and is skipped silently when it isn't):

The easiest way to get them is built in — downloads + unpacks
everything, platform-aware, idempotent, resumable by re-running:

```
ups-prep models [--models ./models]   # ~900 MB total
# or the "Download models" button in the GUI
```

```
models/
  sherpa-onnx-v2.0.1-<platform>-shared*/   sherpa-onnx binaries
    bin/sherpa-onnx-offline-source-separation   vocal separation
        sherpa-onnx-offline                      ASR
  sherpa-onnx-spleeter-2stems-int8/        separation models
  sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/   ASR model
  rmvpe.onnx                               melody extraction
  sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8/
                                           CTC aligner (English)
  sherpa-onnx-omnilingual-asr-1600-languages-300M-ctc-v2-int8-*/
                                           CTC aligner (multilingual)
```

Binaries resolve from `models/bin/` (if you lay them out yourself),
any `models/sherpa-onnx-*/bin/` (the downloader's layout — keeps the
shared libs next to the exes), or PATH.

Manual setup is still fine — fetch the pieces into `models/` with
this layout and `ups-prep` will find them:

```
# sherpa-onnx binaries — grab the release for your OS
#   (win-x64 / linux-x64+aarch64 / macos-x64+arm64 all exist):
#   https://github.com/k2-fsa/sherpa-onnx/releases

# spleeter int8 separation models:
curl -LO https://github.com/k2-fsa/sherpa-onnx/releases/download/\
source-separation-models/sherpa-onnx-spleeter-2stems-int8.tar.bz2
tar xjf sherpa-onnx-spleeter-2stems-int8.tar.bz2   # into models/

# parakeet ASR model (~490 MB, 25 languages):
curl -LO https://github.com/k2-fsa/sherpa-onnx/releases/download/\
asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2
tar xjf sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2

# rmvpe pitch model — a release asset on this repo:
#   ultra_pi_rust → releases → v0.1.0 → rmvpe.onnx → models/rmvpe.onnx
```

**ASR is Parakeet TDT, not Whisper** — a deliberate choice: TDT heads
emit *native* per-token frame times (real word onsets), while sherpa's
stock Whisper ONNX exports only give segment-level times. Parakeet
runs ~4× faster than faster-whisper turbo on CPU and anchors lyrics
frame-exactly. If the vocal stem won't transcribe (int8 spleeter
artifacts), the raw media audio is tried automatically — and when
even that transcript is thin, the stem itself is rebuilt with
htdemucs (`python -m demucs`, cuda → cpu) before the pipeline gives
up on alignment. The Python prep station uses faster-whisper
`large-v3-turbo`; both are fine — charts are interchangeable either
way.

Chart generation (`genchart.rs` + `ctcalign.rs`; `genchart.py` +
`ctcalign.py` on the Python side — one algorithm, two ports): every
candidate lyric record's text is **forced-aligned against the vocal
stem** — the CTC models (parakeet-ctc-110m for English, omnilingual
300M for other languages) run in-process via ONNX Runtime, emitting
frame log-posteriors in 30 s stitched windows. A Viterbi pass with
`<*>` skip states between lines places each word at ~80 ms resolution
and yields a per-word confidence; the record whose words the model
actually *heard* wins (≥35 % gate). Word onsets then snap to
spectral-flux vocal onsets, ends are voicing-bounded and capped
(never crossing the next word, never holding through solos), and
low-confidence words retry alternate BPE tokenizations before
accepting their score. Everything bakes to absolute media
milliseconds (`BPM=15000`), so generated charts need no runtime warp.
The older ASR text-matching generator remains as the no-models
fallback; aligned charts carry `lyrics: "ctc-<backend>"` provenance.
Trusted text (USDB drops, YouTube caption tracks) also passes on
**weak anchors** — ≥20 % heard with ≥50 % of lyric lines carrying
monotonic anchor words — because a verified-correct transcript on
murky vocals scores low word-by-word yet still locks across the
song; version-mismatched pairs still get rejected honestly.

Without the models the pipeline still runs — media, artwork, analysis,
imported-chart alignment — just no `.inst.mp4`, no vocal stem, and no
generated chart.

## Platforms

The whole workspace is portable — no unix-only APIs; every external
tool degrades gracefully when absent.

| platform | build | notes |
|---|---|---|
| Raspberry Pi (labwc/Wayland) | `cargo build --release -p ups-app` | fullscreen + 720p out via `scripts/pi-display.sh` (installs the `ultra-pi-star` labwc windowRule + autostart); PipeWire mic monitor active; renders at 720p by default (`UPS_RENDER_RES=0` for native) |
| Windows | `cargo build --release -p ups-tv` | works today; `ffmpeg.exe` on PATH; windowed 1280×720 (no /sys probe) — Esc quits |
| macOS | `cargo build --release -p ups-tv` | `brew install ffmpeg`; build natively on the Mac (no practical cross-compile); fonts auto-resolve to Helvetica |

Tagged releases (`v*`) build `ups-win-x64`, `ups-linux-x64` and
`ups-macos-arm64` bundles automatically — see
`.github/workflows/release.yml`; `workflow_dispatch` can run it
manually.

Runtime deps: `ffmpeg` on PATH (video). Optional on Linux only:
`pw-loopback`/`wpctl`/`pw-dump` for the speaker mic monitor — without
them scoring still works, you just don't hear yourself.

Standalone player (the light way to try it):

```
ups-tv <library-root> <search>   # e.g. ups-tv D:\songs "billie jean"
```

Full party server (phone join + queue + host controls):

```
ups-app --media <library-root> [--tv]   # --tv adds the native screen
```

License: GPL-3.0 (matching the source project and the WorldParty code
it ports).
