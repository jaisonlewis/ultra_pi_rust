//! Optional native window for the prep pipeline — build with
//! `--features gui`, then `ups-prep --gui` or a bare double-click
//! opens it. Wraps the same `prep`/`run_batch` entry points the CLI
//! uses; progress lines arrive over the `say!` tee.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

use eframe::egui;

const DONE: &str = "job://done";
const ERR: &str = "job://error ";
const HIT: &str = "hit://";

enum Job {
    Queue,
    Search,
    Batch,
    Models,
    Tools,
}

/// One prepared song in the on-screen job list — fills in as the
/// pipeline prints its `[i/total] artist — title` markers, so a
/// playlist line expands into its real member songs.
#[derive(Clone, PartialEq)]
enum JobState {
    Running,
    Done,
    Failed,
}

struct JobItem {
    label: String,
    state: JobState,
}

fn add_tools_to_path(models_dir: &str) {
    crate::models::add_bin_to_path(Path::new(models_dir));
}

// -- persisted prefs ---------------------------------------------------------

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Prefs {
    library: String,
    models: String,
    guide: f32,
    no_separate: bool,
    hevc: bool,
}

fn prefs_path() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    #[cfg(not(windows))]
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|_| {
            std::env::var("HOME")
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("ultra-pi-star").join("prep-gui.json")
}

fn load_prefs() -> Prefs {
    std::fs::read_to_string(prefs_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_prefs(app: &PrepApp) {
    let p = Prefs {
        library: app.library.clone(),
        models: app.models.clone(),
        guide: app.guide,
        no_separate: app.no_separate,
        hevc: app.hevc,
    };
    if let Ok(s) = serde_json::to_string(&p) {
        let path = prefs_path();
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(path, s);
    }
}

// -- first-run setup status ---------------------------------------------------

/// One checklist row's state.
struct Step {
    ok: bool,
    detail: String,
}

/// What the pipeline actually checks for under the models dir —
/// keeps the checklist honest instead of "does the dir exist".
fn model_step(models_dir: &str) -> Step {
    let m = Path::new(models_dir);
    let mut missing: Vec<&str> = Vec::new();
    if !crate::separate::have_models(m) {
        missing.push("vocal separation");
    }
    if !crate::ctcalign::have_model(m) {
        missing.push("lyric aligner");
    }
    if !crate::rmvpe::have_model(m) {
        missing.push("pitch model");
    }
    let sherpa = crate::models::find_bin(
        m,
        if cfg!(windows) {
            "sherpa-onnx-offline.exe"
        } else {
            "sherpa-onnx-offline"
        },
    )
    .is_some();
    if !sherpa {
        missing.push("sherpa binaries");
    }
    if missing.is_empty() {
        Step { ok: true, detail: "ready".into() }
    } else {
        Step { ok: false, detail: format!("missing {}", missing.join(", ")) }
    }
}

fn tool_on_path(name: &str) -> bool {
    std::process::Command::new(name)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// First existing dir wins: explicit --models/--library args, then
/// saved prefs, then $UPS_MODELS_DIR / "models". A relative "models"
/// in prefs only ever resolved against the launch cwd — meaningless
/// for a double-clicked binary, so don't let it shadow real dirs.
fn pick_dir<'a>(cands: &[&'a str]) -> &'a str {
    cands.iter()
        .find(|c| !c.is_empty() && Path::new(c).is_dir())
        .copied()
        .unwrap_or_else(|| cands.first().copied().unwrap_or("models"))
}

pub fn run(cli: Option<&crate::Args>) -> anyhow::Result<()> {
    let cli_models = cli.map(|a| a.models.clone());
    let cli_lib = cli.map(|a| a.library.clone());
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Ultra Pi Star — song prep")
            .with_inner_size([780.0, 640.0])
            .with_min_inner_size([560.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native("Ultra Pi Star — song prep", opts, Box::new(move |cc| {
        // boombox skin to match the web UI: warm charcoal, phosphor
        // amber accents
        let mut v = egui::Visuals::dark();
        v.panel_fill = egui::Color32::from_rgb(0x16, 0x12, 0x10);
        v.window_fill = egui::Color32::from_rgb(0x20, 0x1a, 0x15);
        v.extreme_bg_color = egui::Color32::from_rgb(0x13, 0x10, 0x09);
        v.faint_bg_color = egui::Color32::from_rgb(0x2b, 0x23, 0x1b);
        let amber = egui::Color32::from_rgb(0xff, 0xb5, 0x45);
        v.selection.bg_fill = egui::Color32::from_rgb(0x66, 0x50, 0x1e);
        v.hyperlink_color = amber;
        v.widgets.noninteractive.fg_stroke.color =
            egui::Color32::from_rgb(0xed, 0xe4, 0xd3);
        v.widgets.active.bg_fill = amber;
        v.widgets.active.fg_stroke.color =
            egui::Color32::from_rgb(0x1a, 0x12, 0x08);
        cc.egui_ctx.set_visuals(v);
        Ok(Box::new(PrepApp::new(
            cli_models.as_deref(), cli_lib.as_deref())))
    }))
    .map_err(|e| anyhow::anyhow!("window: {e}"))
}

struct PrepApp {
    queue: String,
    library: String,
    models: String,
    artist: String,
    title: String,
    chart: String,
    guide: f32,
    no_separate: bool,
    hevc: bool,
    search: String,
    hits: Vec<(String, String, bool, bool)>, // url,label,in-lib,checked
    packs: Vec<(String, bool)>,   // language pack id → selected
    jobs: Vec<JobItem>,                 // songs seen so far this run
    jobs_total: usize,                  // last [i/total] count
    busy: bool,
    status: String,
    log: std::collections::VecDeque<String>,
    rx: Option<Receiver<String>>,
    // setup checklist caches — the spawn-a-process checks are too
    // slow to run every frame
    tools: Option<(bool, bool)>,        // yt-dlp, ffmpeg on PATH
    model_status: Option<Step>,         // recomputed on dir/job change
    saved_sig: String,                  // last persisted prefs fingerprint
    setup_open: bool,                   // user manually toggled the card
}

impl PrepApp {
    fn new(cli_models: Option<&Path>, cli_library: Option<&Path>)
            -> Self {
        let prefs = load_prefs();
        let env_models = std::env::var("UPS_MODELS_DIR")
            .unwrap_or_else(|_| "models".into());
        let cli_m = cli_models
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let models = pick_dir(&[&cli_m, &prefs.models, &env_models])
            .to_string();
        let cli_l = cli_library
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        // library "." is the CLI default, not a choice — prefs beat it
        let library = if cli_l != "." && !cli_l.is_empty() {
            cli_l
        } else {
            prefs.library
        };
        let sel = crate::models::load_packs(
            std::path::Path::new(&models));
        let mut packs: Vec<(String, bool)> = crate::models::ASR_PACKS
            .iter().map(|(id, ..)| (*id, sel.contains(*id)))
            .map(|(id, on)| (id.to_string(), on))
            .collect();
        packs.extend(crate::models::FONT_PACKS.iter()
            .map(|(s, ..)| (format!("font:{s}"),
                            sel.contains(&format!("font:{s}")))));
        PrepApp {
            queue: String::new(),
            library,
            models,
            artist: String::new(),
            title: String::new(),
            chart: String::new(),
            guide: prefs.guide.max(0.0),
            no_separate: prefs.no_separate,
            hevc: prefs.hevc,
            search: String::new(),
            hits: Vec::new(),
            packs,
            busy: false,
            status: String::new(),
            jobs: Vec::new(),
            jobs_total: 0,
            log: std::collections::VecDeque::new(),
            rx: None,
            tools: None,
            model_status: None,
            saved_sig: String::new(),
            setup_open: false,
        }
    }

    fn args(&self, batch: bool) -> crate::Args {
        crate::Args {
            source: String::new(),
            library: PathBuf::from(self.library.trim()),
            models: if self.models.trim().is_empty() {
                PathBuf::from("models")
            } else {
                PathBuf::from(self.models.trim())
            },
            chart: (!self.chart.trim().is_empty())
                .then(|| PathBuf::from(self.chart.trim())),
            artist: (!self.artist.trim().is_empty())
                .then(|| self.artist.trim().to_string()),
            title: (!self.title.trim().is_empty())
                .then(|| self.title.trim().to_string()),
            guide: self.guide,
            no_separate: self.no_separate,
            hevc: self.hevc,
            cookies: std::env::var("UPS_YTDLP_COOKIES").ok()
                .filter(|s| !s.is_empty()),
            dl_models: false,
            batch,
            shard: 0,
            shards: 1,
            align_diag: false,
            gui: false,
            force: false,
        }
    }

    fn start(&mut self, job: Job) {
        let (tx, rx) = channel();
        crate::set_log_sink(Some(tx.clone()));
        self.rx = Some(rx);
        self.busy = true;
        self.status = "working…".into();
        self.jobs.clear();
        self.jobs_total = 0;
        crate::models::CANCEL.store(
            false, std::sync::atomic::Ordering::Relaxed);
        add_tools_to_path(&self.models_dir());
        // missing models don't hard-fail (prep degrades gracefully),
        // but a first-timer should know *why* output is limited
        if matches!(job, Job::Queue | Job::Batch) {
            let s = self.model_step();
            if !s.ok {
                self.log.push_back(format!(
                    "note: {} — output will be limited; 'Download \
                     models' fetches the full pack", s.detail));
            }
        }
        let args = self.args(matches!(job, Job::Batch));
        let queue_urls: Vec<String> = self.queue.lines()
            .flat_map(|l| l.split_whitespace())
            .map(str::to_string)
            .collect();
        let query = self.search.trim().to_string();
        let packs: std::collections::HashSet<String> =
            self.packs.iter().filter(|(_, on)| *on)
                .map(|(id, _)| id.clone()).collect();
        std::thread::spawn(move || {
            let r = match job {
                Job::Queue => crate::prep_many(&args, &queue_urls),
                Job::Search => crate::yt_search(&args, &query, 15)
                    .map(|hits| {
                    let have = if args.library.as_os_str().is_empty() {
                        Default::default()
                    } else {
                        crate::library_video_ids(&args.library)
                    };
                    for (url, label) in hits {
                        let id = url.rsplit('=').next().unwrap_or("");
                        let _ = tx.send(format!(
                            "{HIT}{url}\t{label}\t{}",
                            have.contains(id)));
                    }
                }),
                Job::Batch => crate::run_batch(&args),
                Job::Models =>
                    crate::models::download(&args.models, Some(&packs)),
                Job::Tools =>
                    crate::models::fetch_tools(&args.models),
            };
            let _ = tx.send(match r {
                Ok(()) => DONE.to_string(),
                Err(e) => format!("{ERR}{e:#}"),
            });
        });
    }

    /// Persist the checkbox set to <models>/langs.json — the file the
    /// CLI `models` download and future GUI launches both read.
    fn save_pack_selection(&self) {
        let set: std::collections::HashSet<String> =
            self.packs.iter().filter(|(_, on)| *on)
                .map(|(id, _)| id.clone()).collect();
        let mdir = if self.models.trim().is_empty() {
            PathBuf::from("models")
        } else {
            PathBuf::from(self.models.trim())
        };
        if let Err(e) = crate::models::save_packs(&mdir, &set) {
            eprintln!("packs save failed: {e}");
        }
    }

    fn models_dir(&self) -> String {
        if self.models.trim().is_empty() {
            "models".into()
        } else {
            self.models.trim().to_string()
        }
    }

    /// Fingerprint of the persisted fields — a change means the prefs
    /// file is stale and gets rewritten.
    fn prefs_sig(&self) -> String {
        format!("{}|{}|{}|{}|{}", self.library.trim(),
                self.models.trim(), self.guide,
                self.no_separate, self.hevc)
    }

    fn model_step(&mut self) -> Step {
        if self.model_status.is_none() {
            self.model_status = Some(model_step(&self.models_dir()));
        }
        Step {
            ok: self.model_status.as_ref().unwrap().ok,
            detail: self.model_status.as_ref().unwrap().detail.clone(),
        }
    }

    /// `[3/38] Artist — Title` log line → (3, 38, "Artist — Title").
    fn job_marker(m: &str) -> Option<(usize, usize, String)> {
        let m = m.trim_start();
        let close = m.strip_prefix('[')?.find(']')?;
        let (num, rest) = m[1..close].split_once('/')?;
        let name = m[close + 1..].trim();
        Some((num.parse().ok()?, rest.parse().ok()?,
              name.to_string()))
    }

    /// One checklist row: ✓/✗ marker, step name, detail, action.
    fn step_row(ui: &mut egui::Ui, n: usize, name: &str, s: &Step,
                add_contents: impl FnOnce(&mut egui::Ui)) {
        ui.horizontal(|ui| {
            let (mark, col) = if s.ok {
                ("✔", egui::Color32::from_rgb(60, 180, 90))
            } else {
                ("✗", egui::Color32::from_rgb(220, 80, 70))
            };
            ui.label(egui::RichText::new(mark).color(col).strong());
            ui.label(format!("{n}. {name}"));
            ui.label(egui::RichText::new(&s.detail).weak());
            add_contents(ui);
        });
    }

    /// The first-run checklist — shown expanded until every step is
    /// green, then collapses into a one-line "setup complete" strip
    /// that can be reopened.
    fn setup_card(&mut self, ui: &mut egui::Ui) {
        add_tools_to_path(&self.models_dir());
        if self.tools.is_none() {
            self.tools = Some((tool_on_path("yt-dlp"),
                               tool_on_path("ffmpeg")));
        }
        let (ytdlp, ffmpeg) = self.tools.unwrap();
        let tools = Step {
            ok: ytdlp && ffmpeg,
            detail: if ytdlp && ffmpeg {
                "yt-dlp + ffmpeg".into()
            } else {
                let mut m: Vec<&str> = Vec::new();
                if !ytdlp { m.push("yt-dlp"); }
                if !ffmpeg { m.push("ffmpeg"); }
                format!("{} not found", m.join(" + "))
            },
        };
        let lib = Step {
            ok: !self.library.trim().is_empty()
                && Path::new(self.library.trim()).is_dir(),
            detail: if self.library.trim().is_empty() {
                "pick the folder prepared songs go into".into()
            } else if Path::new(self.library.trim()).is_dir() {
                self.library.trim().to_string()
            } else {
                "folder does not exist".into()
            },
        };
        let models = self.model_step();
        let all_ok = tools.ok && lib.ok && models.ok;

        if all_ok && !self.setup_open {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("✔ setup complete")
                    .color(egui::Color32::from_rgb(60, 180, 90)));
                if ui.small_button("show").clicked() {
                    self.setup_open = true;
                }
            });
            return;
        }

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Getting started")
                    .strong());
                if all_ok && ui.small_button("hide").clicked() {
                    self.setup_open = false;
                }
            });
            Self::step_row(ui, 1, "Tools", &tools, |ui| {
                if !tools.ok {
                    let b = ui.add_enabled(!self.busy,
                        egui::Button::new("Install").small()
                    ).on_hover_text(
                        "downloads yt-dlp + ffmpeg static builds \
                         into the models dir — no admin needed");
                    if b.clicked() {
                        self.start(Job::Tools);
                    }
                }
            });
            Self::step_row(ui, 2, "Library folder", &lib, |ui| {
                if ui.small_button("Browse…").clicked() {
                    if let Some(p) =
                            rfd::FileDialog::new().pick_folder() {
                        self.library = p.display().to_string();
                    }
                }
            });
            Self::step_row(ui, 3, "AI models (~900 MB)", &models, |ui| {
                if !models.ok {
                    let b = ui.add_enabled(!self.busy,
                        egui::Button::new("Download models").small());
                    if b.clicked() {
                        self.start(Job::Models);
                    }
                }
            });
            if !all_ok {
                ui.label(egui::RichText::new(
                    "finish these, then paste a song or playlist \
                     link below").weak().italics());
            }
        });
    }

    fn field(ui: &mut egui::Ui, label: &str, s: &mut String,
             hint: &str,
             browse: Option<fn() -> Option<PathBuf>>) {
        ui.label(label).on_hover_text(hint);
        ui.add(egui::TextEdit::singleline(s).desired_width(430.0)
            .hint_text(hint))
            .on_hover_text(hint);
        if let Some(pick) = browse {
            if ui.button("Browse…").clicked() {
                if let Some(p) = pick() {
                    *s = p.display().to_string();
                }
            }
        } else {
            ui.label("");
        }
        ui.end_row();
    }
}

impl eframe::App for PrepApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // drain log lines + completion sentinel from the worker
        if let Some(rx) = &self.rx {
            let mut drained: Vec<String> = Vec::new();
            while let Ok(m) = rx.try_recv() {
                drained.push(m);
            }
            for m in drained {
                if m == DONE {
                    self.busy = false;
                    let done = self.jobs.iter()
                        .filter(|j| j.state == JobState::Done).count();
                    self.status = if self.jobs.is_empty() {
                        "done".into()
                    } else {
                        format!("done — {}/{} songs", done,
                                self.jobs.len())
                    };
                    for it in self.jobs.iter_mut()
                            .filter(|j| j.state == JobState::Running) {
                        it.state = JobState::Done;
                    }
                    crate::set_log_sink(None);
                    self.log.push_back("— finished —".into());
                    // a Models job just wrote new files — recheck
                    self.model_status = None;
                    self.tools = None;
                } else if let Some(e) = m.strip_prefix(ERR) {
                    self.busy = false;
                    self.status = format!("failed: {e}");
                    crate::set_log_sink(None);
                    self.log.push_back(format!("FAILED: {e}"));
                } else if let Some(h) = m.strip_prefix(HIT) {
                    let mut p = h.split('\t');
                    if let (Some(u), Some(l), Some(hv)) =
                            (p.next(), p.next(), p.next()) {
                        self.hits.push((u.to_string(), l.to_string(),
                                        hv == "true", false));
                    }
                } else if let Some((i, n, name)) = Self::job_marker(&m) {
                    // [i/N] Artist — Title — a song just started
                    while self.jobs.len() < i - 1 {
                        self.jobs.push(JobItem {
                            label: format!("song {}", self.jobs.len() + 1),
                            state: JobState::Done,
                        });
                    }
                    for it in self.jobs.iter_mut()
                            .filter(|j| j.state == JobState::Running) {
                        it.state = JobState::Done;
                    }
                    self.jobs.push(JobItem {
                        label: name, state: JobState::Running });
                    self.jobs_total = n;
                } else if m.trim_start().starts_with("failed:")
                        && self.jobs.last()
                            .is_some_and(|j| j.state == JobState::Running) {
                    self.jobs.last_mut().unwrap().state = JobState::Failed;
                } else {
                    // cap the pane — batch over a big library would
                    // otherwise grow without bound
                    if self.log.len() >= 4000 {
                        self.log.pop_front();
                    }
                    self.log.push_back(m);
                }
            }
        }
        if self.busy {
            ctx.request_repaint_after(
                std::time::Duration::from_millis(100));
        }

        // persist library/models/options the moment they change —
        // a first-timer shouldn't retype paths on relaunch
        let sig = self.prefs_sig();
        if sig != self.saved_sig {
            save_prefs(self);
            self.saved_sig = sig;
        }

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.busy {
                    ui.spinner();
                    if ui.small_button("cancel")
                        .on_hover_text(
                            "stop the current job — the download loop \
                             aborts at the next chunk")
                        .clicked()
                    {
                        crate::models::CANCEL.store(
                            true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                ui.label(&self.status);
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Ultra Pi Star — song prep");
            ui.label(
                "Paste links below — each becomes a karaoke-ready \
                 song in the library folder (karaoke video, chart, \
                 art). A playlist link prepares every video in it.",
            );
            ui.add_space(6.0);

            self.setup_card(ui);
            ui.add_space(6.0);

            let can_act = !self.busy;

            // --- the job: links in, prepared songs out --------------
            ui.add_enabled_ui(can_act, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(
                        "Prepare — one link or file per line:")
                        .strong());
                    if ui.small_button("add a media file…")
                        .on_hover_text(
                            "pick a local mp4/mkv/mp3 — its path goes \
                             in as a line")
                        .clicked()
                    {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("media", &[
                                "mp4", "mkv", "webm", "mp3",
                                "m4a", "ogg", "wav", "flac",
                            ])
                            .pick_file()
                        {
                            self.queue.push_str(
                                &p.display().to_string());
                            self.queue.push('\n');
                        }
                    }
                });
                ui.label(egui::RichText::new(
                    "a YouTube video, a whole playlist, or a media \
                     file path — playlists expand to every video")
                    .weak().small());
                ui.add(egui::TextEdit::multiline(&mut self.queue)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text(
                        "https://youtube.com/playlist?list=…\n\
                         https://youtu.be/…\n\
                         C:\\Music\\song.mp4"));

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let queue_ok = !self.library.trim().is_empty()
                        && self.queue.lines()
                            .any(|l| !l.trim().is_empty());
                    let go = egui::Button::new(
                        egui::RichText::new("▶  Prepare").strong())
                        .fill(egui::Color32::from_rgb(0x66, 0x50, 0x1e));
                    if ui
                        .add_enabled(can_act && queue_ok, go)
                        .on_hover_text(
                            "download → normalize → separate → chart \
                             every line above, in order")
                        .clicked()
                    {
                        self.start(Job::Queue);
                    }
                    if self.library.trim().is_empty() {
                        ui.label(egui::RichText::new(
                            "set the Library folder in Options first")
                            .weak());
                    }
                });
            });

            // --- live job list — one LED per song --------------------
            if !self.jobs.is_empty() {
                ui.add_space(4.0);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                    let done = self.jobs.iter()
                        .filter(|j| j.state == JobState::Done).count();
                    let failed = self.jobs.iter()
                        .filter(|j| j.state == JobState::Failed).count();
                    let mut head = format!(
                        "{done} of {} done",
                        self.jobs_total.max(self.jobs.len()));
                    if failed > 0 {
                        head.push_str(&format!(" · {failed} failed"));
                    }
                    ui.label(egui::RichText::new(head).weak().small());
                    for it in &self.jobs {
                        let (mark, col) = match it.state {
                            JobState::Done =>
                                ("●", egui::Color32::from_rgb(
                                    60, 180, 90)),
                            JobState::Failed =>
                                ("✗", egui::Color32::from_rgb(
                                    220, 80, 70)),
                            JobState::Running =>
                                ("◐", egui::Color32::from_rgb(
                                    0xff, 0xb5, 0x45)),
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(mark).color(col));
                            ui.label(&it.label);
                        });
                    }
                    let queued =
                        self.jobs_total.saturating_sub(self.jobs.len());
                    if queued > 0 {
                        ui.label(egui::RichText::new(
                            format!("○ {queued} more queued"))
                            .weak());
                    }
                });
            }
            ui.add_space(6.0);

            ui.add_enabled_ui(can_act, |ui| {
                // --- find songs — adds links to the box above --------
                ui.horizontal(|ui| {
                    ui.label("Find songs:").on_hover_text(
                        "search YouTube without leaving the window — \
                         check the results you want and 'Queue \
                         checked' adds their links to the box above");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .desired_width(330.0)
                            .hint_text("artist title…"))
                        .on_hover_text(
                            "e.g. 'fleetwood mac dreams' — Enter \
                             searches too");
                    let go = resp.lost_focus()
                        && ui.input(|i| i.key_pressed(
                            egui::Key::Enter));
                    if (ui.button("Search")
                            .on_hover_text("search YouTube")
                            .clicked() || go)
                        && !self.search.trim().is_empty()
                    {
                        self.hits.clear();
                        self.start(Job::Search);
                    }
                    let any = self.hits.iter().any(|h| h.3);
                    if ui.add_enabled(any,
                            egui::Button::new("Queue checked"))
                        .on_hover_text(
                            "append the ticked results to the box \
                             above")
                        .clicked()
                    {
                        for h in self.hits.iter().filter(|h| h.3) {
                            self.queue.push_str(&h.0);
                            self.queue.push('\n');
                        }
                        self.hits.retain(|h| !h.3);
                    }
                });
                if !self.hits.is_empty() {
                    egui::ScrollArea::vertical()
                        .max_height(120.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for h in &mut self.hits {
                                ui.horizontal(|ui| {
                                    let cb = egui::Checkbox::new(
                                        &mut h.3, &h.1);
                                    if h.2 {
                                        ui.add_enabled(false, cb)
                                            .on_hover_text(
                                                "already in the \
                                                 library");
                                    } else {
                                        ui.add(cb);
                                    }
                                });
                            }
                        });
                }

                ui.add_space(6.0);
                egui::CollapsingHeader::new("Options")
                    .default_open(false)
                    .show(ui, |ui| {
                egui::Grid::new("form")
                    .num_columns(3)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        Self::field(ui, "Library", &mut self.library,
                            "destination root for prepared songs — \
                             the folder tree that syncs to the \
                             pendrive (e.g. station-out)",
                            Some(|| {
                                rfd::FileDialog::new().pick_folder()
                            }));
                        Self::field(ui, "Models", &mut self.models,
                            "AI model pack dir (spleeter, parakeet, \
                             rmvpe) — 'Download models' fills it",
                            Some(|| {
                                rfd::FileDialog::new().pick_folder()
                            }));
                        Self::field(ui, "Artist (opt.)",
                                    &mut self.artist,
                            "override the artist name — YouTube \
                             metadata fills this in automatically",
                            None);
                        Self::field(ui, "Title (opt.)",
                                    &mut self.title,
                            "override the song title — YouTube \
                             metadata fills this in automatically",
                            None);
                        Self::field(ui, "Chart (opt.)",
                                    &mut self.chart,
                            "import a hand-made .txt/.upsong chart \
                             instead of generating one from ASR+pitch",
                            Some(|| {
                                rfd::FileDialog::new()
                                    .add_filter("chart",
                                                &["txt", "upsong"])
                                    .pick_file()
                            }));
                        ui.label("Guide vocal").on_hover_text(
                            "how loud the vocals stay in the karaoke \
                             track — 0 = pure instrumental");
                        ui.add(egui::Slider::new(&mut self.guide,
                            0.0..=0.5)
                            .text("level"));
                        ui.checkbox(&mut self.no_separate,
                                    "skip vocal separation")
                            .on_hover_text(
                                "no spleeter pass — no karaoke track \
                                 or vocal stem (chart still gets made)");
                        ui.checkbox(&mut self.hevc,
                                    "HEVC karaoke video")
                            .on_hover_text(
                                "encode .inst.mp4 as HEVC — the Pi 5 \
                                 decodes it in hardware, h264 it can't");
                        ui.end_row();
                    });

                ui.add_space(4.0);
                egui::CollapsingHeader::new("Language packs")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(
                            "what 'Download models' fetches on top \
                             of the base pack — whisper covers every \
                             language at once; fonts let the TV \
                             render native scripts");
                        ui.horizontal(|ui| {
                            ui.label("ASR:").on_hover_text(
                                "whisper auto-detects the song's \
                                 language and transcribes it; pick \
                                 the size that fits — tiny is fine \
                                 for most, small is more accurate");
                            let mut changed = false;
                            for (id, on) in self.packs.iter_mut()
                                    .filter(|(id, _)| {
                                        !id.starts_with("font:")}) {
                                let label = crate::models::ASR_PACKS
                                    .iter().find(|(pid, ..)| *pid == id)
                                    .map(|(.., l)| *l)
                                    .unwrap_or(id.as_str());
                                changed |= ui.checkbox(on, label)
                                    .changed();
                            }
                            if changed {
                                self.save_pack_selection();
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Fonts:").on_hover_text(
                                "native-script fonts the TV renderer \
                                 falls back to — tick the scripts \
                                 your songs use");
                            let mut changed = false;
                            for (id, on) in self.packs.iter_mut()
                                    .filter(|(id, _)| {
                                        id.starts_with("font:")}) {
                                let name = ups_core::romanize
                                    ::script_name(id.trim_start_matches(
                                        "font:"));
                                changed |= ui.checkbox(on, name)
                                    .changed();
                            }
                            if changed {
                                self.save_pack_selection();
                            }
                        });
                    });

                ui.add_space(4.0);
                ui.label(egui::RichText::new(
                    "tip: a free usdb.animux.de login gets you \
                     human-timed chart text for most songs — save it \
                     in <library>/usdb.yaml ({ user:, pass: }) and \
                     prep downloads it automatically").weak())
                    .on_hover_text(
                        "chart text is aligned to YOUR media — the \
                         chart's own studio-MP3 timing is never \
                         trusted. Sign up free at usdb.animux.de");

                    });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("maintenance:").weak());
                let batch_ok = !self.library.trim().is_empty();
                if ui
                    .add_enabled(can_act && batch_ok,
                                 egui::Button::new(
                                     "regenerate library charts")
                                     .small())
                    .on_hover_text(
                        "re-run ASR + pitch + chart generation on \
                         every generated chart under the library")
                    .clicked()
                {
                    self.start(Job::Batch);
                }
                if ui
                    .add_enabled(can_act,
                                 egui::Button::new("download models")
                                     .small())
                    .on_hover_text(
                        "fetch sherpa binaries + spleeter + parakeet \
                         + rmvpe (~900 MB) into the models dir")
                    .clicked()
                {
                    self.start(Job::Models);
                }
            });

            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.log {
                        ui.label(
                            egui::RichText::new(line.as_str())
                                .monospace(),
                        );
                    }
                });
        });
    }
}
