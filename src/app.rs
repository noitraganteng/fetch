//! Window glue: fills the Slint globals from the backend and routes callbacks.
//! Everything here runs on the UI thread; blocking work goes to a thread and
//! comes back through `slint::invoke_from_event_loop`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, Timer, VecModel, Weak};

use crate::formats::{self, CodecFamily, FormatCatalog, FormatChoice};
use crate::jobs::{self, Inner, Job, JobSpec, Notify, VideoInfo};
use crate::settings::{self, Settings};
use crate::{portable_update, sidecar, thumbs, updater};

slint::include_modules!();

const AUDIO_FORMATS: [&str; 4] = ["mp3", "m4a", "opus", "best"];
const CHANNELS: [&str; 2] = ["nightly", "stable"];
const QUEUE_THUMB: (u32, u32) = (192, 108);
const MEDIA_THUMB: (u32, u32) = (416, 234);

struct Ui {
    window: Weak<AppWindow>,
    inner: Arc<Inner>,
    notify: Notify,
    info: Option<VideoInfo>,
    catalog: Option<FormatCatalog>,
    selected: Option<FormatChoice>,
    queued: bool,
    fetch_gen: u64,
    // None while loading or after a failed load (not retried).
    thumbs: HashMap<String, Option<Image>>,
    thumb_tx: mpsc::Sender<thumbs::Request>,
    jobs_model: Rc<VecModel<JobRow>>,
    toast_timer: Timer,
    app_latest: Option<String>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Run `f` with the UI state and window, if both still exist.
fn with_ui(f: impl FnOnce(&mut Ui, &AppWindow)) {
    UI.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(ui) = guard.as_mut() else { return };
        let Some(window) = ui.window.upgrade() else { return };
        f(ui, &window);
    });
}

/// Run blocking `work` on a thread, then `done` back on the UI thread.
fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut Ui, &AppWindow, T) + Send + 'static,
) {
    std::thread::spawn(move || {
        let value = work();
        let _ = slint::invoke_from_event_loop(move || with_ui(|ui, w| done(ui, w, value)));
    });
}

fn clean_error(message: &str) -> String {
    message.trim_start_matches("Error:").trim().to_string()
}

pub fn run(inner: Arc<Inner>) -> Result<(), slint::PlatformError> {
    let window = AppWindow::new()?;

    // Backend changes arrive from worker threads; coalesce them into one
    // model refresh per event-loop turn.
    let pending = Arc::new(AtomicBool::new(false));
    let notify: Notify = Arc::new(move || {
        if !pending.swap(true, Ordering::SeqCst) {
            let pending = pending.clone();
            let _ = slint::invoke_from_event_loop(move || {
                pending.store(false, Ordering::SeqCst);
                with_ui(sync_jobs);
            });
        }
    });

    let thumb_tx = thumbs::spawn_worker(|key, pixels| {
        let _ = slint::invoke_from_event_loop(move || {
            with_ui(|ui, w| {
                ui.thumbs.insert(key, pixels.map(Image::from_rgba8));
                sync_jobs(ui, w);
                sync_media_thumb(ui, w);
            })
        });
    });

    let jobs_model = Rc::new(VecModel::<JobRow>::default());
    window.global::<Queue>().set_jobs(ModelRc::from(jobs_model.clone()));
    window.global::<Prefs>().set_app_version(env!("CARGO_PKG_VERSION").into());

    UI.with(|cell| {
        *cell.borrow_mut() = Some(Ui {
            window: window.as_weak(),
            inner: inner.clone(),
            notify: notify.clone(),
            info: None,
            catalog: None,
            selected: None,
            queued: false,
            fetch_gen: 0,
            thumbs: HashMap::new(),
            thumb_tx,
            jobs_model,
            toast_timer: Timer::default(),
            app_latest: None,
        })
    });

    wire_shell(&window);
    wire_new_download(&window);
    wire_queue(&window);
    wire_prefs(&window);

    with_ui(|ui, w| {
        let current = current_settings(ui);
        load_prefs(w, &current);
        sync_jobs(ui, w);
    });
    {
        let inner = inner.clone();
        std::thread::spawn(move || {
            // The engine check runs `yt-dlp --version` (~2 s cold), so it runs here,
            // off the window's path but before queued jobs use the engine.
            crate::updater::startup_rollback();
            std::thread::spawn(crate::sidecar::ensure_sidecars);
            jobs::kick(inner, notify)
        });
    }
    // Quiet app-update check shortly after start.
    Timer::single_shot(Duration::from_millis(2500), || check_app(true));

    window.run()
}

fn current_settings(ui: &Ui) -> Settings {
    ui.inner.settings.lock().map(|s| s.clone()).unwrap_or_default()
}

/* ---------------------------------------------------------------- shell */

fn wire_shell(window: &AppWindow) {
    let shell = window.global::<Shell>();
    shell.on_view_changed(|view| {
        if view == 2 {
            with_ui(|ui, w| load_prefs(w, &current_settings(ui)));
            refresh_tools();
            refresh_engine();
        }
    });
    shell.on_dismiss_toast(|| with_ui(|_, w| w.global::<Shell>().set_toast_visible(false)));
}

fn toast(ui: &Ui, w: &AppWindow, ok: bool, text: String) {
    let shell = w.global::<Shell>();
    shell.set_toast_ok(ok);
    shell.set_toast_text(text.into());
    shell.set_toast_visible(true);
    ui.toast_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(4200), || {
        with_ui(|_, w| w.global::<Shell>().set_toast_visible(false))
    });
}

fn show_view(w: &AppWindow, view: i32) {
    w.global::<Shell>().set_view(view);
    w.global::<Shell>().invoke_view_changed(view);
}

/* --------------------------------------------------------- new download */

fn wire_new_download(window: &AppWindow) {
    let nd = window.global::<NewDl>();
    nd.on_fetch(|| with_ui(start_fetch));
    nd.on_url_edited(|| {
        with_ui(|ui, w| {
            if ui.queued {
                ui.queued = false;
                sync_selection(ui, w);
            }
        })
    });
    nd.on_clear(|| {
        with_ui(|ui, w| {
            ui.fetch_gen += 1;
            ui.info = None;
            ui.catalog = None;
            ui.selected = None;
            ui.queued = false;
            let nd = w.global::<NewDl>();
            nd.set_url(SharedString::new());
            nd.set_loading(false);
            nd.set_error(SharedString::new());
            nd.set_has_info(false);
        })
    });
    nd.on_select(|key| {
        with_ui(|ui, w| {
            let Some(catalog) = &ui.catalog else { return };
            let found = catalog
                .groups
                .iter()
                .flat_map(|g| g.choices.iter())
                .chain(catalog.audio.iter())
                .find(|c| c.key == key.as_str())
                .cloned();
            if let Some(choice) = found {
                w.global::<NewDl>().set_tab(if choice.kind == "audio" { 1 } else { 0 });
                ui.selected = Some(choice);
                sync_selection(ui, w);
            }
        })
    });
    nd.on_tab_changed(|tab| {
        with_ui(|ui, w| {
            ui.selected = ui.catalog.as_ref().and_then(|c| default_choice(c, tab));
            sync_selection(ui, w);
        })
    });
    nd.on_add(|| with_ui(add_download));
}

fn start_fetch(ui: &mut Ui, w: &AppWindow) {
    let nd = w.global::<NewDl>();
    let url = nd.get_url().trim().to_string();
    if url.is_empty() {
        nd.set_error("Paste a video link to get started.".into());
        return;
    }
    ui.fetch_gen += 1;
    let generation = ui.fetch_gen;
    ui.info = None;
    ui.catalog = None;
    ui.selected = None;
    ui.queued = false;
    nd.set_loading(true);
    nd.set_error(SharedString::new());
    nd.set_has_info(false);
    let settings = current_settings(ui);
    background(
        move || jobs::fetch_info(&url, &settings),
        move |ui, w, result| {
            if generation != ui.fetch_gen {
                return;
            }
            let nd = w.global::<NewDl>();
            nd.set_loading(false);
            match result {
                Ok(info) => show_info(ui, w, info),
                Err(error) => nd.set_error(clean_error(&error).into()),
            }
        },
    );
}

fn default_choice(catalog: &FormatCatalog, tab: i32) -> Option<FormatChoice> {
    if tab == 1 {
        return catalog.audio.first().cloned();
    }
    let all = || catalog.groups.iter().flat_map(|g| g.choices.iter());
    all()
        .find(|c| c.height == Some(1080) && c.codec_family == Some(CodecFamily::H264))
        .or_else(|| all().next())
        .cloned()
}

fn to_choice(c: &FormatChoice) -> Choice {
    let title = if c.kind == "audio" {
        c.label.clone()
    } else {
        format!("{} · {}", c.container.to_uppercase(), c.codec)
    };
    Choice {
        key: c.key.clone().into(),
        title: title.into(),
        size: size_text(c).into(),
        badge: c.badge.clone().unwrap_or_default().into(),
        smaller: c.smaller,
    }
}

fn size_text(c: &FormatChoice) -> String {
    match c.size_bytes {
        None => "size unknown".into(),
        Some(bytes) => format!("{}{}", if c.size_approx { "~" } else { "" }, format_bytes(Some(bytes))),
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn show_info(ui: &mut Ui, w: &AppWindow, info: VideoInfo) {
    let nd = w.global::<NewDl>();
    let catalog = formats::build_catalog(&info);

    nd.set_title(info.title.clone().into());
    nd.set_site(info.site.clone().unwrap_or_else(|| "Web".into()).to_uppercase().into());
    nd.set_live(info.is_live);
    nd.set_duration(info.duration.filter(|d| *d > 0.0).map(|d| format_duration(Some(d))).unwrap_or_default().into());
    let page = info.webpage_url.clone().unwrap_or_else(|| nd.get_url().trim().to_string());
    nd.set_page_url(page.into());
    let mut stats = format!("{} resolutions · {} audio formats", catalog.groups.len(), catalog.audio.len());
    if let Some(h) = catalog.max_height {
        stats.push_str(&format!(" · up to {h}p"));
    }
    nd.set_stats(stats.into());

    let all: Vec<&FormatChoice> = catalog.groups.iter().flat_map(|g| g.choices.iter()).collect();
    let pick = |h: u32| all.iter().find(|c| c.height == Some(h) && c.codec_family == Some(CodecFamily::H264));
    let presets = [
        ("Best quality", all.first().map(|c| c.key.clone())),
        ("1080p MP4", pick(1080).map(|c| c.key.clone())),
        ("720p MP4", pick(720).map(|c| c.key.clone())),
        ("Audio MP3", catalog.audio.iter().find(|a| a.key == "audio-mp3").map(|c| c.key.clone())),
    ];
    nd.set_presets(model(
        presets
            .into_iter()
            .map(|(label, key)| Preset { label: label.into(), key: key.unwrap_or_default().into() })
            .collect(),
    ));
    nd.set_groups(model(
        catalog
            .groups
            .iter()
            .map(|g| ChoiceGroup {
                label: g.label.clone().into(),
                choices: model(g.choices.iter().map(to_choice).collect()),
            })
            .collect(),
    ));
    nd.set_audio_rows(model(
        catalog
            .audio
            .chunks(2)
            .map(|pair| ChoiceGroup { label: SharedString::new(), choices: model(pair.iter().map(to_choice).collect()) })
            .collect(),
    ));
    nd.set_raw_rows(model(
        formats::advanced_formats(&info.formats)
            .iter()
            .map(|f| {
                let height = f.height.filter(|h| *h > 0.0);
                RawRow {
                    id: f.format_id.clone().into(),
                    kind: if height.is_some() { "video" } else { "audio" }.into(),
                    res: height.map(|h| format!("{}p", h.round())).unwrap_or_else(|| "—".into()).into(),
                    container: f.ext.clone().unwrap_or_else(|| "?".into()).to_uppercase().into(),
                    codecs: format!(
                        "{} / {}",
                        f.vcodec.as_deref().unwrap_or("-"),
                        f.acodec.as_deref().unwrap_or("-")
                    )
                    .into(),
                }
            })
            .collect(),
    ));

    nd.set_tab(0);
    ui.selected = default_choice(&catalog, 0);
    ui.catalog = Some(catalog);
    ui.info = Some(info);
    nd.set_has_info(true);
    sync_selection(ui, w);
    sync_media_thumb(ui, w);
}

fn sync_selection(ui: &Ui, w: &AppWindow) {
    let nd = w.global::<NewDl>();
    let selected = ui.selected.as_ref();
    nd.set_selected_key(selected.map(|c| c.key.clone()).unwrap_or_default().into());
    nd.set_selected_label(selected.map(|c| c.label.clone()).unwrap_or_default().into());
    nd.set_selector(selected.map(|c| c.selector.clone()).unwrap_or_default().into());
    let label = if ui.queued {
        "Added to queue".to_string()
    } else {
        match selected.and_then(|c| c.size_bytes.map(|b| (b, c.size_approx))) {
            Some((bytes, approx)) if bytes > 0.0 => {
                format!("Download {}{}", if approx { "~" } else { "" }, format_bytes(Some(bytes)))
            }
            _ => "Download".into(),
        }
    };
    nd.set_download_label(label.into());
    nd.set_can_download(selected.is_some() && !ui.queued);
    nd.set_queued(ui.queued);
}

fn thumb_key(url: &str, size: (u32, u32)) -> String {
    format!("{}x{}:{url}", size.0, size.1)
}

fn thumb_for(ui: &mut Ui, url: Option<&str>, size: (u32, u32)) -> Option<Image> {
    let url = url?;
    let key = thumb_key(url, size);
    if let Some(cached) = ui.thumbs.get(&key) {
        return cached.clone();
    }
    ui.thumbs.insert(key.clone(), None);
    let _ = ui.thumb_tx.send(thumbs::Request { key, url: url.to_string(), width: size.0, height: size.1 });
    None
}

fn sync_media_thumb(ui: &mut Ui, w: &AppWindow) {
    let url = ui.info.as_ref().and_then(|i| i.thumbnail.clone());
    // Keep only the current media thumbnail at this size.
    let keep = url.as_deref().map(|u| thumb_key(u, MEDIA_THUMB));
    let prefix = thumb_key("", MEDIA_THUMB);
    ui.thumbs.retain(|k, _| !k.starts_with(&prefix) || Some(k) == keep.as_ref());
    let image = thumb_for(ui, url.as_deref(), MEDIA_THUMB);
    let nd = w.global::<NewDl>();
    nd.set_has_thumb(image.is_some());
    nd.set_thumb(image.unwrap_or_default());
}

fn add_download(ui: &mut Ui, w: &AppWindow) {
    let (Some(info), Some(choice)) = (ui.info.clone(), ui.selected.clone()) else { return };
    let nd = w.global::<NewDl>();
    let title = if info.title.is_empty() { "Untitled".to_string() } else { info.title.clone() };
    let audio = choice.kind == "audio";
    let spec = JobSpec {
        url: info.webpage_url.clone().unwrap_or_else(|| nd.get_url().trim().to_string()),
        title: title.clone(),
        thumbnail: info.thumbnail.clone(),
        kind: choice.kind.to_string(),
        preset_label: choice.label.clone(),
        selector: choice.selector.clone(),
        audio_format: audio.then(|| choice.audio_format.clone().unwrap_or_else(|| choice.container.clone())),
        merge_format: choice.merge_format.clone(),
        max_height: choice.height,
    };
    nd.set_error(SharedString::new());
    match jobs::enqueue(&ui.inner, &ui.notify, spec) {
        Ok(_) => {
            ui.queued = true;
            sync_selection(ui, w);
            toast(ui, w, true, format!("Added “{title}” to the queue."));
            show_view(w, 1);
        }
        Err(error) => nd.set_error(clean_error(&error).into()),
    }
}

/* ---------------------------------------------------------------- queue */

fn wire_queue(window: &AppWindow) {
    type Action = fn(&Arc<Inner>, &Notify, &str) -> Result<(), String>;
    fn act(action: Action) -> impl Fn(SharedString) {
        move |id| {
            with_ui(|ui, w| {
                if let Err(error) = action(&ui.inner, &ui.notify, &id) {
                    toast(ui, w, false, clean_error(&error));
                }
            })
        }
    }
    let q = window.global::<Queue>();
    q.on_pause(act(jobs::pause));
    q.on_resume(act(jobs::resume));
    q.on_cancel(act(jobs::cancel));
    q.on_retry(act(jobs::retry));
    q.on_clear_finished(|| with_ui(|ui, _| jobs::clear_finished(&ui.inner, &ui.notify)));
}

fn status_label(status: &str) -> &'static str {
    match status {
        "queued" => "Queued",
        "downloading" => "Downloading",
        "merging" => "Merging",
        "paused" => "Paused",
        "done" => "Complete",
        "error" => "Failed",
        "canceled" => "Canceled",
        _ => "Unknown",
    }
}

fn job_row(job: &Job, thumb: Option<Image>) -> JobRow {
    let p = job.progress.as_ref();
    let percent = p.and_then(|p| p.percent);
    let downloading = job.status == "downloading";
    let merging = job.status == "merging";
    let indeterminate = downloading && (p.map_or(true, |p| p.indeterminate) || percent.is_none());

    let mut nums = String::new();
    if downloading || merging {
        if let (false, Some(pc)) = (indeterminate, percent) {
            nums.push_str(&format!("{pc:.1}%"));
        }
        if let Some(done) = p.and_then(|p| p.downloaded) {
            nums.push_str(&format!(" {}", format_bytes(Some(done as f64))));
            if let Some(total) = p.and_then(|p| p.total).filter(|t| *t > 0) {
                nums.push_str(&format!(" / {}", format_bytes(Some(total as f64))));
            }
        }
        if let Some(speed) = p.and_then(|p| p.speed).filter(|s| *s > 0.0) {
            nums.push_str(&format!(" · {}", format_speed(Some(speed))));
        }
        if let Some(eta) = p.and_then(|p| p.eta).filter(|e| *e > 0) {
            nums.push_str(&format!(" · {}", format_eta(Some(eta as f64))));
        }
    }
    let stage = if merging {
        "Merging video and audio…".to_string()
    } else {
        p.map(|p| p.stage.clone()).unwrap_or_else(|| "Starting…".into())
    };
    let note = if job.status == "paused" {
        match percent {
            Some(pc) => format!("Paused at {pc:.0}%. Resume continues from the partial file."),
            None => "Paused. Resume continues from the partial file.".into(),
        }
    } else {
        String::new()
    };

    JobRow {
        id: job.id.clone().into(),
        title: job.title.clone().into(),
        audio: job.kind == "audio",
        preset: job.preset_label.clone().into(),
        attempt: if job.attempt > 1 { format!("attempt {}", job.attempt) } else { String::new() }.into(),
        status: job.status.clone().into(),
        status_label: status_label(&job.status).into(),
        active: matches!(job.status.as_str(), "downloading" | "merging" | "queued" | "paused"),
        percent: percent.unwrap_or(0.0) as f32,
        indeterminate,
        stage: stage.into(),
        nums: nums.trim().to_string().into(),
        note: note.into(),
        error: if job.status == "error" { job.error.clone().unwrap_or_default() } else { String::new() }.into(),
        output: if job.status == "done" { job.output_path.clone().unwrap_or_default() } else { String::new() }.into(),
        has_thumb: thumb.is_some(),
        thumb: thumb.unwrap_or_default(),
        leaving: false,
    }
}

fn sync_jobs(ui: &mut Ui, w: &AppWindow) {
    let jobs = ui.inner.jobs.lock().map(|g| g.clone()).unwrap_or_default();
    // Drop queue thumbnails of jobs that were cleared.
    let prefix = thumb_key("", QUEUE_THUMB);
    let live: std::collections::HashSet<String> =
        jobs.iter().filter_map(|j| j.thumbnail.as_deref()).map(|u| thumb_key(u, QUEUE_THUMB)).collect();
    ui.thumbs.retain(|k, _| !k.starts_with(&prefix) || live.contains(k));
    let rows: Vec<JobRow> = jobs
        .iter()
        .map(|j| {
            let thumb = thumb_for(ui, j.thumbnail.as_deref(), QUEUE_THUMB);
            job_row(j, thumb)
        })
        .collect();

    apply_rows(&ui.jobs_model, rows);

    let count = |s: &str| jobs.iter().filter(|j| j.status == s).count() as i32;
    let active = jobs
        .iter()
        .filter(|j| matches!(j.status.as_str(), "downloading" | "merging" | "queued" | "paused"))
        .count() as i32;
    let finished = jobs.len() as i32 - active;
    let q = w.global::<Queue>();
    q.set_active(active);
    q.set_paused(count("paused"));
    q.set_done(count("done"));
    q.set_failed(count("error"));
    q.set_has_finished(finished > 0);
    q.set_summary(
        if jobs.is_empty() {
            "Nothing in progress.".to_string()
        } else {
            format!("{active} active · {finished} finished")
        }
        .into(),
    );
    w.global::<Shell>().set_active_count(active);
}

/// How long a removed card stays in the model: the 180ms fade, then the
/// 500ms fold in `Rise`, plus a little slack.
const LEAVE_MS: u64 = 760;

/// Brings the model in line with `rows` without rebuilding it, so cards that
/// stay keep their state and only new cards play the enter animation.
/// Removed rows are flagged `leaving` (the UI fades and folds them) and
/// dropped from the model once that is over.
fn apply_rows(model: &VecModel<JobRow>, rows: Vec<JobRow>) {
    let keep: std::collections::HashSet<_> = rows.iter().map(|r| r.id.clone()).collect();
    for i in 0..model.row_count() {
        let Some(mut old) = model.row_data(i) else { continue };
        if !old.leaving && !keep.contains(&old.id) {
            old.leaving = true;
            let id = old.id.clone();
            model.set_row_data(i, old);
            Timer::single_shot(Duration::from_millis(LEAVE_MS), move || {
                with_ui(|ui, _| {
                    let m = &ui.jobs_model;
                    if let Some(i) = (0..m.row_count()).find(|&i| m.row_data(i).is_some_and(|r| r.leaving && r.id == id)) {
                        m.remove(i);
                    }
                })
            });
        }
    }

    // Walk the wanted order; `pos` is where the next row belongs in the model.
    let mut pos = 0;
    for row in &rows {
        let found = (0..model.row_count()).find(|&i| model.row_data(i).is_some_and(|r| !r.leaving && r.id == row.id));
        match found {
            Some(j) if j >= pos => {
                if model.row_data(j).as_ref() != Some(row) {
                    model.set_row_data(j, row.clone());
                }
                pos = j + 1;
            }
            // Reordered: rare, rebuild without animation.
            Some(_) => {
                model.set_vec(rows);
                return;
            }
            None => {
                model.insert(pos, row.clone());
                pos += 1;
            }
        }
    }
}

/* ------------------------------------------------------------- settings */

fn wire_prefs(window: &AppWindow) {
    let prefs = window.global::<Prefs>();
    prefs.on_browse(|| {
        let mut start = String::new();
        with_ui(|_, w| start = w.global::<Prefs>().get_download_dir().to_string());
        background(
            move || {
                let mut dialog = rfd::FileDialog::new().set_title("Choose a download folder");
                if std::path::Path::new(&start).is_dir() {
                    dialog = dialog.set_directory(&start);
                }
                dialog.pick_folder()
            },
            |_, w, folder| {
                if let Some(folder) = folder {
                    let prefs = w.global::<Prefs>();
                    prefs.set_download_dir(folder.to_string_lossy().to_string().into());
                    prefs.set_dirty(true);
                }
            },
        );
    });
    prefs.on_save(|| with_ui(save_prefs));
    prefs.on_recheck_tools(refresh_tools);
    prefs.on_check_engine(|| {
        with_ui(|ui, w| {
            let prefs = w.global::<Prefs>();
            prefs.set_engine_busy("check".into());
            prefs.set_engine_note(SharedString::new());
            let settings = current_settings(ui);
            background(
                move || updater::check(&settings),
                |_, w, status| {
                    let note = if let Some(error) = &status.error {
                        error.clone()
                    } else if status.update_available {
                        format!("Engine {} is available.", status.latest_tag.clone().unwrap_or_default())
                    } else {
                        "The engine is up to date.".into()
                    };
                    set_engine(w, &status);
                    let prefs = w.global::<Prefs>();
                    prefs.set_engine_note(note.into());
                    prefs.set_engine_busy(SharedString::new());
                },
            );
        })
    });
    prefs.on_update_engine(|| {
        with_ui(|ui, w| {
            let prefs = w.global::<Prefs>();
            prefs.set_engine_busy("apply".into());
            prefs.set_engine_note("Downloading and verifying the engine…".into());
            let settings = current_settings(ui);
            background(
                move || updater::apply(&settings),
                |_, w, result| {
                    let note = match &result {
                        Ok(status) => {
                            set_engine(w, status);
                            if status.update_available {
                                "Update finished, but a newer build is still listed. Check again.".to_string()
                            } else {
                                format!(
                                    "Engine updated to {}.",
                                    status.version.clone().unwrap_or_else(|| "the latest build".into())
                                )
                            }
                        }
                        Err(error) => clean_error(error),
                    };
                    let prefs = w.global::<Prefs>();
                    prefs.set_engine_note(note.into());
                    prefs.set_engine_busy(SharedString::new());
                },
            );
        })
    });
    prefs.on_check_app(|| check_app(false));
    prefs.on_install_app(|| {
        with_ui(|ui, w| {
            if ui.app_latest.is_none() {
                return;
            }
            let prefs = w.global::<Prefs>();
            prefs.set_app_busy("install".into());
            prefs.set_app_note("Downloading and verifying the update… Fetch will restart.".into());
            background(
                // On a real update the new build is already running; close this one.
                || portable_update::apply(|| { let _ = slint::quit_event_loop(); }),
                |ui, w, result| {
                    let prefs = w.global::<Prefs>();
                    prefs.set_app_busy(SharedString::new());
                    match result {
                        Ok(_) => {
                            ui.app_latest = None;
                            prefs.set_app_latest(SharedString::new());
                            prefs.set_app_note("Fetch is up to date.".into());
                        }
                        Err(error) => prefs.set_app_note(clean_error(&error).into()),
                    }
                },
            );
        })
    });
}

fn load_prefs(w: &AppWindow, s: &Settings) {
    let prefs = w.global::<Prefs>();
    prefs.set_download_dir(s.download_dir.clone().into());
    prefs.set_template(s.filename_template.clone().into());
    prefs.set_audio_index(AUDIO_FORMATS.iter().position(|f| *f == s.audio_format).unwrap_or(0) as i32);
    prefs.set_concurrent_index((s.max_concurrent.clamp(1, 2) - 1) as i32);
    prefs.set_keep_partial(s.keep_partial_on_cancel);
    prefs.set_channel_index(CHANNELS.iter().position(|c| *c == s.engine_channel).unwrap_or(0) as i32);
    prefs.set_js_index(if s.use_js_runtime { 0 } else { 1 });
    prefs.set_dirty(false);
    let nd = w.global::<NewDl>();
    nd.set_dest_path(s.download_dir.clone().into());
    nd.set_dest_template(s.filename_template.clone().into());
}

fn save_prefs(ui: &mut Ui, w: &AppWindow) {
    let prefs = w.global::<Prefs>();
    let pick = |list: &[&str], i: i32| list.get(i.max(0) as usize).unwrap_or(&list[0]).to_string();
    let draft = Settings {
        download_dir: prefs.get_download_dir().to_string(),
        filename_template: prefs.get_template().to_string(),
        audio_format: pick(&AUDIO_FORMATS, prefs.get_audio_index()),
        max_concurrent: (prefs.get_concurrent_index().clamp(0, 1) + 1) as usize,
        engine_channel: pick(&CHANNELS, prefs.get_channel_index()),
        use_js_runtime: prefs.get_js_index() == 0,
        keep_partial_on_cancel: prefs.get_keep_partial(),
    }
    .sanitized();
    prefs.set_saving(true);
    let result = settings::save(&draft);
    prefs.set_saving(false);
    match result {
        Ok(()) => {
            if let Ok(mut current) = ui.inner.settings.lock() {
                *current = draft.clone();
            }
            {
                let inner = ui.inner.clone();
                let notify = ui.notify.clone();
                std::thread::spawn(move || jobs::kick(inner, notify));
            }
            load_prefs(w, &draft);
            toast(ui, w, true, "Settings saved.".into());
        }
        Err(error) => toast(ui, w, false, clean_error(&error)),
    }
}

fn refresh_tools() {
    with_ui(|_, w| w.global::<Prefs>().set_tools_loading(true));
    background(sidecar::probe_all, |_, w, tools| {
        let prefs = w.global::<Prefs>();
        prefs.set_tools(model(
            tools
                .into_iter()
                .map(|t| Tool {
                    name: t.name.into(),
                    ok: t.ok,
                    version: t.version.or(t.error).unwrap_or_else(|| "not found".into()).into(),
                    path: t.path.unwrap_or_else(|| "—".into()).into(),
                })
                .collect(),
        ));
        prefs.set_tools_loading(false);
    });
}

fn refresh_engine() {
    with_ui(|ui, _| {
        let settings = current_settings(ui);
        background(move || updater::status(&settings), |_, w, status| set_engine(w, &status));
    });
}

fn set_engine(w: &AppWindow, status: &updater::EngineStatus) {
    let prefs = w.global::<Prefs>();
    prefs.set_engine_version(status.version.clone().unwrap_or_default().into());
    prefs.set_engine_ok(status.version.is_some());
    prefs.set_engine_update(
        if status.update_available {
            status.latest_tag.clone().unwrap_or_else(|| "latest".into())
        } else {
            String::new()
        }
        .into(),
    );
}

fn check_app(quiet: bool) {
    with_ui(|_, w| {
        let prefs = w.global::<Prefs>();
        prefs.set_app_busy("check".into());
        if !quiet {
            prefs.set_app_note(SharedString::new());
        }
    });
    background(portable_update::check, move |ui, w, status| {
        let prefs = w.global::<Prefs>();
        ui.app_latest = if status.update_available { status.latest_version.clone() } else { None };
        prefs.set_app_latest(ui.app_latest.clone().unwrap_or_default().into());
        if let Some(error) = &status.error {
            if !quiet {
                prefs.set_app_note(error.clone().into());
            }
        } else if status.update_available {
            prefs.set_app_note(format!("Fetch {} is available.", status.latest_version.unwrap_or_default()).into());
        } else if !quiet {
            prefs.set_app_note("Fetch is up to date.".into());
        }
        prefs.set_app_busy(SharedString::new());
    });
}

/* ----------------------------------------------------------- formatting */

pub fn format_bytes(bytes: Option<f64>) -> String {
    let Some(mut value) = bytes.filter(|b| b.is_finite() && *b > 0.0) else {
        return "unknown".into();
    };
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if value >= 100.0 || unit == 0 { 0 } else if value >= 10.0 { 1 } else { 2 };
    format!("{value:.digits$} {}", units[unit])
}

pub fn format_duration(seconds: Option<f64>) -> String {
    let Some(s) = seconds.filter(|s| s.is_finite() && *s >= 0.0) else { return String::new() };
    let total = s.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn format_speed(bytes_per_second: Option<f64>) -> String {
    match bytes_per_second.filter(|b| *b > 0.0) {
        Some(b) => format!("{}/s", format_bytes(Some(b))),
        None => String::new(),
    }
}

pub fn format_eta(seconds: Option<f64>) -> String {
    let Some(s) = seconds.filter(|s| s.is_finite() && *s > 0.0) else { return String::new() };
    let total = s.round() as u64;
    if total >= 3600 {
        format!("{}h {}m left", total / 3600, ((total % 3600) as f64 / 60.0).round() as u64)
    } else if total >= 60 {
        format!("{}m {}s left", total / 60, total % 60)
    } else {
        format!("{total}s left")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, title: &str) -> JobRow {
        JobRow { id: id.into(), title: title.into(), ..Default::default() }
    }

    #[test]
    fn apply_rows_inserts_updates_and_flags_leaving() {
        let model = VecModel::from(vec![row("a", "A"), row("b", "B")]);
        // New job on top, `a` updated, `b` removed.
        apply_rows(&model, vec![row("c", "C"), row("a", "A2")]);
        let ids: Vec<_> = model.iter().map(|r| (r.id.to_string(), r.title.to_string(), r.leaving)).collect();
        assert_eq!(
            ids,
            [("c".into(), "C".into(), false), ("a".into(), "A2".into(), false), ("b".into(), "B".into(), true)]
        );
        // A leaving row is not matched again; the job coming back is a new row.
        apply_rows(&model, vec![row("c", "C"), row("a", "A2"), row("b", "B")]);
        assert_eq!(model.row_count(), 4);
        assert_eq!(model.iter().filter(|r| r.leaving).count(), 1);
    }

    #[test]
    fn formats_bytes() {
        assert_eq!(format_bytes(None), "unknown");
        assert_eq!(format_bytes(Some(0.0)), "unknown");
        assert_eq!(format_bytes(Some(512.0)), "512 B");
        assert_eq!(format_bytes(Some(1536.0)), "1.50 KB");
        assert_eq!(format_bytes(Some(41_600_000.0)), "39.7 MB");
        assert_eq!(format_bytes(Some(150.0 * 1024.0 * 1024.0)), "150 MB");
    }

    #[test]
    fn formats_times() {
        assert_eq!(format_duration(Some(65.0)), "1:05");
        assert_eq!(format_duration(Some(3725.0)), "1:02:05");
        assert_eq!(format_duration(None), "");
        assert_eq!(format_eta(Some(42.0)), "42s left");
        assert_eq!(format_eta(Some(125.0)), "2m 5s left");
        assert_eq!(format_eta(Some(7260.0)), "2h 1m left");
        assert_eq!(format_speed(Some(2048.0)), "2.00 KB/s");
        assert_eq!(format_speed(Some(0.0)), "");
    }

    #[test]
    fn paused_job_row_shows_resume_note() {
        let job = Job {
            id: "1".into(),
            url: "https://x".into(),
            title: "T".into(),
            thumbnail: None,
            kind: "video".into(),
            preset_label: "1080p".into(),
            selector: "b".into(),
            audio_format: None,
            merge_format: None,
            max_height: None,
            status: "paused".into(),
            progress: Some(jobs::Progress {
                percent: Some(42.4),
                downloaded: None,
                total: None,
                speed: None,
                eta: None,
                indeterminate: false,
                stage: "downloading".into(),
            }),
            error: Some("old".into()),
            output_path: None,
            work_dir: String::new(),
            created_at: 0,
            attempt: 2,
        };
        let row = job_row(&job, None);
        assert_eq!(row.note.as_str(), "Paused at 42%. Resume continues from the partial file.");
        assert_eq!(row.status_label.as_str(), "Paused");
        assert_eq!(row.attempt.as_str(), "attempt 2");
        assert!(row.active && row.error.is_empty() && row.nums.is_empty());
    }
}
