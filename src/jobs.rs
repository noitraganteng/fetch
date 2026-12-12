use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};


use crate::paths;
use crate::settings::Settings;
use crate::sidecar;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub percent: Option<f64>,
    pub downloaded: Option<u64>,
    pub total: Option<u64>,
    pub speed: Option<f64>,
    pub eta: Option<u64>,
    pub indeterminate: bool,
    pub stage: String,
}

impl Progress {
    fn starting() -> Self {
        Self {
            percent: None,
            downloaded: None,
            total: None,
            speed: None,
            eta: None,
            indeterminate: true,
            stage: "starting".to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub url: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub kind: String,
    pub preset_label: String,
    pub selector: String,
    pub audio_format: Option<String>,
    pub merge_format: Option<String>,
    pub max_height: Option<u32>,
    pub status: String,
    pub progress: Option<Progress>,
    pub error: Option<String>,
    pub output_path: Option<String>,
    pub work_dir: String,
    pub created_at: i64,
    pub attempt: u32,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JobSpec {
    pub url: String,
    pub title: String,
    pub thumbnail: Option<String>,
    pub kind: String,
    pub preset_label: String,
    pub selector: String,
    pub audio_format: Option<String>,
    pub merge_format: Option<String>,
    pub max_height: Option<u32>,
}

pub struct JobControl {
    pub cancel: AtomicBool,
    pub pause: AtomicBool,
    pub child: Mutex<Option<Child>>,
}

impl JobControl {
    fn new() -> Self {
        Self {
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            child: Mutex::new(None),
        }
    }
}

pub struct Inner {
    pub settings: Mutex<Settings>,
    pub jobs: Mutex<Vec<Job>>,
    pub controls: Mutex<HashMap<String, Arc<JobControl>>>,
}

impl Inner {
    pub fn new(settings: Settings, jobs: Vec<Job>) -> Arc<Self> {
        Arc::new(Self {
            settings: Mutex::new(settings),
            jobs: Mutex::new(jobs),
            controls: Mutex::new(HashMap::new()),
        })
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    pub id: String,
    pub title: String,
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
    pub site: Option<String>,
    pub webpage_url: Option<String>,
    pub is_live: bool,
    pub formats: Value,
}

#[derive(Deserialize, Debug)]
struct ProbeStream {
    codec_type: Option<String>,
    height: Option<u32>,
}

#[derive(Deserialize, Debug)]
struct ProbeFormat {
    duration: Option<String>,
    format_name: Option<String>,
}

#[derive(Deserialize, Debug)]
struct Probe {
    format: Option<ProbeFormat>,
    streams: Option<Vec<ProbeStream>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Called whenever a job or the queue changes; the UI re-reads `Inner::jobs`.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

fn emit_job(notify: &Notify, _job: &Job) {
    notify();
}

pub fn emit_queue(notify: &Notify, _inner: &Inner) {
    notify();
}

fn save_jobs(inner: &Inner) {
    let jobs = inner.jobs.lock().map(|g| g.clone()).unwrap_or_default();
    if let Ok(text) = serde_json::to_string_pretty(&jobs) {
        if let Some(parent) = paths::jobs_path().parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(paths::jobs_path(), text);
    }
}

pub fn load_jobs() -> Vec<Job> {
    let text = match std::fs::read_to_string(paths::jobs_path()) {
        Ok(text) => text,
        Err(_) => return Vec::new(),
    };
    let mut jobs: Vec<Job> = serde_json::from_str(&text).unwrap_or_default();
    for job in jobs.iter_mut() {
        // A process cannot survive an app restart: show interrupted work as paused.
        if job.status == "downloading" || job.status == "merging" {
            job.status = "paused".to_string();
            job.progress = None;
        }
    }
    jobs
}

fn update_job<F>(inner: &Inner, id: &str, f: F) -> Option<Job>
where
    F: FnOnce(&mut Job),
{
    let mut jobs = inner.jobs.lock().ok()?;
    let job = jobs.iter_mut().find(|j| j.id == id)?;
    f(job);
    Some(job.clone())
}

pub fn enqueue(inner: &Arc<Inner>, notify: &Notify, spec: JobSpec) -> Result<Job, String> {
    let url = spec.url.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Enter a full link starting with http:// or https://".to_string());
    }
    if spec.selector.trim().is_empty() {
        return Err("No format was selected.".to_string());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let work_dir = paths::work_root().join(&id);
    std::fs::create_dir_all(work_dir.join("tmp")).map_err(|e| e.to_string())?;
    let job = Job {
        id: id.clone(),
        url,
        title: if spec.title.trim().is_empty() {
            "Untitled".to_string()
        } else {
            spec.title
        },
        thumbnail: spec.thumbnail,
        kind: if spec.kind == "audio" { "audio" } else { "video" }.to_string(),
        preset_label: spec.preset_label,
        selector: spec.selector,
        audio_format: spec.audio_format,
        merge_format: spec.merge_format,
        max_height: spec.max_height,
        status: "queued".to_string(),
        progress: None,
        error: None,
        output_path: None,
        work_dir: work_dir.to_string_lossy().to_string(),
        created_at: now_ms(),
        attempt: 1,
    };
    {
        let mut jobs = inner.jobs.lock().map_err(|_| "queue lock poisoned")?;
        jobs.insert(0, job.clone());
    }
    save_jobs(inner);
    emit_job(notify, &job);
    emit_queue(notify, inner);
    kick(inner.clone(), notify.clone());
    Ok(job)
}

/// Start queued jobs while the number of running jobs is below the limit.
pub fn kick(inner: Arc<Inner>, notify: Notify) {
    let max = inner
        .settings
        .lock()
        .map(|s| s.max_concurrent.max(1))
        .unwrap_or(1);
    loop {
        let (running, next_id) = {
            let mut jobs = match inner.jobs.lock() {
                Ok(jobs) => jobs,
                Err(_) => return,
            };
            let running = jobs
                .iter()
                .filter(|j| j.status == "downloading" || j.status == "merging")
                .count();
            if running >= max {
                return;
            }
            match jobs.iter_mut().find(|j| j.status == "queued") {
                Some(job) => {
                    job.status = "downloading".to_string();
                    job.progress = Some(Progress::starting());
                    job.error = None;
                    (running + 1, Some(job.id.clone()))
                }
                None => return,
            }
        };
        let _ = running;
        if let Some(id) = next_id {
            save_jobs(&inner);
            emit_queue(&notify, &inner);
            let inner2 = inner.clone();
            let notify2 = notify.clone();
            std::thread::spawn(move || run_job(inner2, notify2, id));
        } else {
            return;
        }
    }
}

fn build_download_args(job: &Job, settings: &Settings, work: &Path) -> Vec<String> {
    let mut args = sidecar::base_args(settings.use_js_runtime);
    args.extend([
        "--progress".to_string(),
        "--newline".to_string(),
        "--progress-template".to_string(),
        "PROG|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|%(progress._percent_str)s".to_string(),
        "--print".to_string(),
        "after_move:FILE|%(filepath)s".to_string(),
        "--concurrent-fragments".to_string(),
        "4".to_string(),
        "-f".to_string(),
        job.selector.clone(),
    ]);
    if job.kind == "audio" {
        args.push("-x".to_string());
        args.push("--audio-format".to_string());
        args.push(
            job.audio_format
                .clone()
                .filter(|f| !f.is_empty())
                .unwrap_or_else(|| settings.audio_format.clone()),
        );
        args.push("--audio-quality".to_string());
        args.push("0".to_string());
    } else if let Some(merge) = &job.merge_format {
        // yt-dlp aborts with "invalid merge output format" for anything that is
        // not a real mux target (an audio-only container such as mp3, for
        // example), so never hand it a container it will refuse.
        let merge = merge.trim().to_lowercase();
        if matches!(merge.as_str(), "mp4" | "webm" | "mkv") {
            args.push("--merge-output-format".to_string());
            args.push(merge);
        }
    }
    args.push("-P".to_string());
    args.push(format!("temp:{}", work.join("tmp").display()));
    args.push("-P".to_string());
    args.push(format!("home:{}", work.display()));
    args.push("-o".to_string());
    args.push(settings.filename_template.clone());
    args.push(job.url.clone());
    args
}

fn num(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "NA" || trimmed == "N/A" || trimmed == "None" {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

fn parse_progress(line: &str) -> Option<Progress> {
    let rest = line.trim().strip_prefix("PROG|")?;
    let parts: Vec<&str> = rest.split('|').collect();
    if parts.len() < 6 {
        return None;
    }
    let downloaded = num(parts[0]).map(|v| v.max(0.0) as u64);
    let total = num(parts[1]).filter(|v| *v > 0.0).map(|v| v as u64);
    let _estimate = num(parts[2]).filter(|v| *v > 0.0).map(|v| v as u64);
    let speed = num(parts[3]);
    let eta = num(parts[4]).map(|v| v.max(0.0) as u64);
    let _percent_str = num(parts[5]);
    // Fragmented DASH/HLS downloads report a wildly changing estimate and a
    // per-fragment byte count, so only an exact total can drive a percentage.
    let percent = match (total, downloaded) {
        (Some(total), Some(done)) if total > 0 => {
            Some(((done as f64 / total as f64) * 100.0).clamp(0.0, 100.0))
        }
        _ => None,
    };
    Some(Progress {
        percent,
        downloaded,
        total,
        speed,
        eta,
        indeterminate: total.is_none(),
        stage: "downloading".to_string(),
    })
}

fn humanize(stderr: &str) -> String {
    let text = stderr.to_lowercase();
    if text.contains("requested format is not available") {
        return "That format is not available for this video. Pick another quality.".to_string();
    }
    if text.contains("sign in to confirm") || text.contains("not a bot") {
        return "The site asked for a sign-in check. Try again later, or use browser cookies."
            .to_string();
    }
    if text.contains("private video") || text.contains("login required") {
        return "This video is private or needs an account.".to_string();
    }
    if text.contains("video unavailable") || text.contains("not available in your country") {
        return "This video is unavailable in your region.".to_string();
    }
    if text.contains("invalid merge output format") {
        return "The engine rejected the chosen container for this video. Pick another quality."
            .to_string();
    }
    if text.contains("ffmpeg") && text.contains("not") {
        return "ffmpeg is missing, so the streams could not be merged.".to_string();
    }
    if text.contains("not a valid url") || text.contains("is not a valid url") {
        return "That doesn't look like a web link. Paste a full URL starting with http:// or https://."
            .to_string();
    }
    if text.contains("unsupported url") {
        return "That link is not supported by the download engine.".to_string();
    }
    if text.contains("timed out") || text.contains("connection") {
        return "The connection dropped. Check your network and retry.".to_string();
    }
    if text.contains("has_drm") || text.contains("drm protected") {
        return "This video is DRM-protected, which Fetch does not handle.".to_string();
    }
    for marker in ["ERROR:", "error:"] {
        if let Some(line) = stderr
            .lines()
            .map(str::trim)
            .filter(|line| line.contains(marker))
            .last()
        {
            let cleaned = line
                .splitn(2, marker)
                .nth(1)
                .unwrap_or(line)
                .trim()
                .to_string();
            if !cleaned.is_empty() {
                return cleaned.chars().take(300).collect();
            }
        }
    }
    // Nothing tagged as an error: report what the engine last said rather than
    // swallowing it, so the UI always has something actionable to show.
    if let Some(line) = stderr
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("Usage:")
                && !line.starts_with("yt-dlp:")
                && !line.starts_with("youtube-dl:")
        })
        .last()
    {
        return line.chars().take(300).collect();
    }
    "Download failed. The engine did not explain why.".to_string()
}

fn collect_outputs(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.ends_with(".part")
                || name.ends_with(".ytdl")
                || name.ends_with(".temp")
                || name.ends_with(".new")
                || name.starts_with('.')
            {
                continue;
            }
            out.push(path);
        }
    }
    out
}

fn probe_media(ffprobe: &Path, file: &Path) -> Result<Probe, String> {
    let output = sidecar::command(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration,format_name",
            "-show_entries",
            "stream=codec_type,codec_name,height,width",
            "-of",
            "json",
        ])
        .arg(file)
        .output()
        .map_err(|e| format!("ffprobe could not start: {e}"))?;
    if !output.status.success() {
        return Err("ffprobe could not read the downloaded file.".to_string());
    }
    serde_json::from_slice::<Probe>(&output.stdout)
        .map_err(|_| "ffprobe returned unreadable data.".to_string())
}

fn validate(
    files: &[PathBuf],
    probe: &Probe,
    kind: &str,
    max_height: Option<u32>,
    is_live: bool,
) -> Result<(), String> {
    if files.is_empty() {
        return Err("No output file was produced.".to_string());
    }
    if files.len() > 1 {
        return Err(format!(
            "Expected one output file but found {}. Video and audio streams were probably not merged (check ffmpeg).",
            files.len()
        ));
    }
    let streams = probe.streams.as_deref().unwrap_or(&[]);
    if streams.is_empty() {
        return Err("The downloaded file contains no media streams.".to_string());
    }
    let format = probe
        .format
        .as_ref()
        .ok_or("The downloaded file has no recognizable container.")?;
    if format.format_name.as_deref().unwrap_or("").is_empty() {
        return Err("The downloaded file has no recognizable container.".to_string());
    }
    let video: Vec<&ProbeStream> = streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("video"))
        .collect();
    let audio: Vec<&ProbeStream> = streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("audio"))
        .collect();

    if kind == "audio" {
        if audio.is_empty() {
            return Err("The downloaded file has no audio stream.".to_string());
        }
        if !video.is_empty() {
            return Err("Audio-only output still contains a video stream.".to_string());
        }
    } else {
        if video.is_empty() {
            return Err("The downloaded file has no video stream.".to_string());
        }
        if let Some(max) = max_height.filter(|h| *h > 0) {
            let tallest = video.iter().filter_map(|s| s.height).max().unwrap_or(0);
            if tallest > max {
                return Err(format!(
                    "Video is {tallest}p but {max}p was requested."
                ));
            }
        }
    }

    if !is_live {
        if let Some(duration) = format
            .duration
            .as_deref()
            .and_then(|d| d.parse::<f64>().ok())
        {
            if duration <= 0.0 {
                return Err("The downloaded file has zero duration.".to_string());
            }
        }
    }
    Ok(())
}

fn unique_destination(dir: &Path, file_name: &str) -> PathBuf {
    let base = dir.join(file_name);
    if !base.exists() {
        return base;
    }
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for index in 1..1000 {
        let candidate = dir.join(format!("{stem} ({index}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem} (copy){ext}"))
}

fn move_output(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(from, to).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_file(from);
            Ok(())
        }
    }
}

fn run_job(inner: Arc<Inner>, notify: Notify, id: String) {
    let settings = inner
        .settings
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();

    let job = match inner
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.iter().find(|j| j.id == id).cloned())
    {
        Some(job) => job,
        None => return,
    };

    let work = PathBuf::from(&job.work_dir);
    let _ = std::fs::create_dir_all(work.join("tmp"));

    let fail = |message: String| {
        if let Some(updated) = update_job(&inner, &id, |j| {
            j.status = "error".to_string();
            j.error = Some(message.clone());
            j.progress = None;
        }) {
            save_jobs(&inner);
            emit_job(&notify, &updated);
        }
        emit_queue(&notify, &inner);
        kick(inner.clone(), notify.clone());
    };

    // Preflight: yt-dlp always, ffmpeg/ffprobe because merging or extraction is
    // mandatory. Never start a transfer that cannot produce a playable file.
    let Some(engine) = sidecar::engine_path() else {
        return fail("The download engine (yt-dlp) was not found in bin/.".to_string());
    };
    let Some(ffmpeg) = sidecar::resolve("ffmpeg") else {
        return fail("ffmpeg is missing, so the download was blocked before transfer.".to_string());
    };
    let Some(ffprobe) = sidecar::resolve("ffprobe") else {
        return fail("ffprobe is missing, so the output cannot be validated.".to_string());
    };
    let _ = ffmpeg;

    let args = build_download_args(&job, &settings, &work);
    let mut command = sidecar::command(&engine);
    command
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return fail(format!("Could not start the engine: {err}"));
        }
    };

    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => return fail("Could not read engine output.".to_string()),
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => return fail("Could not read engine errors.".to_string()),
    };

    let control = Arc::new(JobControl::new());
    if let Ok(mut controls) = inner.controls.lock() {
        controls.insert(id.clone(), control.clone());
    }
    if let Ok(mut slot) = control.child.lock() {
        *slot = Some(child);
    }

    let stderr_buf = Arc::new(Mutex::new(String::new()));
    let stderr_clone = stderr_buf.clone();
    let stderr_thread = std::thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(mut buf) = stderr_clone.lock() {
                if buf.len() < 32_000 {
                    buf.push_str(&line);
                    buf.push('\n');
                }
            }
        }
    });

    let mut last_emit = Instant::now() - std::time::Duration::from_secs(5);
    let mut captured_file: Option<String> = None;

    let reader = BufReader::new(stdout);
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if let Some(progress) = parse_progress(trimmed) {
            let now = Instant::now();
            if now.duration_since(last_emit).as_millis() >= 200 {
                last_emit = now;
                if let Some(updated) = update_job(&inner, &id, |j| {
                    j.progress = Some(progress);
                    j.status = "downloading".to_string();
                }) {
                    emit_job(&notify, &updated);
                }
            }
            continue;
        }
        if let Some(path) = trimmed.strip_prefix("FILE|") {
            captured_file = Some(path.trim().to_string());
            continue;
        }
        let new_stage = if trimmed.starts_with("[Merger]") {
            Some("merging")
        } else if trimmed.starts_with("[ExtractAudio]") {
            Some("extracting audio")
        } else if trimmed.starts_with("[Metadata]") {
            Some("writing metadata")
        } else {
            None
        };
        if let Some(new_stage) = new_stage {
            let merging = new_stage == "merging";
            if let Some(updated) = update_job(&inner, &id, |j| {
                if let Some(progress) = j.progress.as_mut() {
                    progress.stage = new_stage.to_string();
                    if merging {
                        progress.percent = Some(100.0);
                        progress.indeterminate = false;
                    }
                }
                if merging {
                    j.status = "merging".to_string();
                }
            }) {
                save_jobs(&inner);
                emit_job(&notify, &updated);
            }
        }
    }

    let status = {
        let mut slot = control.child.lock().ok();
        match slot.as_mut().and_then(|s| s.take()) {
            Some(mut child) => child.wait().ok(),
            None => None,
        }
    };
    let _ = stderr_thread.join();
    if let Ok(mut controls) = inner.controls.lock() {
        controls.remove(&id);
    }

    let was_paused = control.pause.load(Ordering::SeqCst);
    let was_canceled = control.cancel.load(Ordering::SeqCst);

    if was_paused {
        if let Some(updated) = update_job(&inner, &id, |j| {
            j.status = "paused".to_string();
            if let Some(progress) = j.progress.as_mut() {
                progress.stage = "paused".to_string();
                progress.speed = None;
                progress.eta = None;
            }
        }) {
            save_jobs(&inner);
            emit_job(&notify, &updated);
        }
        emit_queue(&notify, &inner);
        kick(inner.clone(), notify.clone());
        return;
    }

    if was_canceled {
        if !settings.keep_partial_on_cancel {
            let _ = std::fs::remove_dir_all(&work);
        }
        if let Some(updated) = update_job(&inner, &id, |j| {
            j.status = "canceled".to_string();
            j.progress = None;
            j.error = None;
        }) {
            save_jobs(&inner);
            emit_job(&notify, &updated);
        }
        emit_queue(&notify, &inner);
        kick(inner.clone(), notify.clone());
        return;
    }

    let stderr_text = stderr_buf
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    match status {
        Some(status) if status.success() => {}
        Some(status) => {
            let _ = status.code();
            return fail(humanize(&stderr_text));
        }
        None => {
            return fail("The engine stopped unexpectedly.".to_string());
        }
    }

    let files = collect_outputs(&work);
    let probe = match files.first() {
        Some(file) => probe_media(&ffprobe, file),
        None => Err("No output file was produced.".to_string()),
    };
    let probe = match probe {
        Ok(probe) => probe,
        Err(reason) => return fail(reason),
    };
    if let Err(reason) = validate(
        &files,
        &probe,
        &job.kind,
        job.max_height,
        false,
    ) {
        return fail(reason);
    }

    let file = if let Some(path) = captured_file
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        path
    } else {
        files[0].clone()
    };
    let file_name = file
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".to_string());
    let destination = unique_destination(&settings.download_path(), &file_name);
    if let Err(err) = move_output(&file, &destination) {
        return fail(format!("Could not move the finished file: {err}"));
    }
    let _ = std::fs::remove_dir_all(&work);

    if let Some(updated) = update_job(&inner, &id, |j| {
        j.status = "done".to_string();
        j.output_path = Some(destination.to_string_lossy().to_string());
        j.error = None;
        j.progress = Some(Progress {
            percent: Some(100.0),
            downloaded: None,
            total: None,
            speed: None,
            eta: Some(0),
            indeterminate: false,
            stage: "done".to_string(),
        });
    }) {
        save_jobs(&inner);
        emit_job(&notify, &updated);
    }
    emit_queue(&notify, &inner);
    kick(inner.clone(), notify.clone());
}

/* ------------------------------------------------------------------ */
/* Commands                                                            */
/* ------------------------------------------------------------------ */

pub fn fetch_info(url: &str, settings: &Settings) -> Result<VideoInfo, String> {
    let engine = sidecar::engine_path()
        .ok_or_else(|| "The download engine (yt-dlp) was not found in bin/.".to_string())?;
    let mut args: Vec<String> = vec![
        "-J".into(),
        "--skip-download".into(),
        "--no-warnings".into(),
    ];
    args.extend(sidecar::base_args(settings.use_js_runtime));
    args.push(url.to_string());

    let mut command = sidecar::command(&engine);
    command.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = command
        .output()
        .map_err(|e| format!("Could not start the engine: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(humanize(&stderr));
    }
    let buf = output.stdout;
    let value: Value =
        serde_json::from_slice(&buf).map_err(|_| "The engine returned unreadable metadata.")?;

    let formats = value
        .get("formats")
        .cloned()
        .unwrap_or_else(|| Value::Array(vec![]));
    if formats.as_array().map(|a| a.is_empty()).unwrap_or(true) {
        return Err("No downloadable formats were found for that link.".to_string());
    }
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Untitled")
        .to_string();
    let duration = value.get("duration").and_then(Value::as_f64);
    let thumbnail = value
        .get("thumbnail")
        .and_then(Value::as_str)
        .map(str::to_string);
    let site = value
        .get("extractor_key")
        .or_else(|| value.get("extractor"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let webpage_url = value
        .get("webpage_url")
        .and_then(Value::as_str)
        .map(str::to_string);
    let is_live = value
        .get("is_live")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Ok(VideoInfo {
        id,
        title,
        duration,
        thumbnail,
        site,
        webpage_url,
        is_live,
        formats,
    })
}

/* ------------------------------------------------------------------ */
/* Queue controls                                                      */
/* ------------------------------------------------------------------ */

fn find_job(inner: &Inner, id: &str) -> Option<Job> {
    inner
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.iter().find(|j| j.id == id).cloned())
}

fn stop_child(control: &Arc<JobControl>, pause: bool, cancel: bool) {
    if pause {
        control.pause.store(true, Ordering::SeqCst);
    }
    if cancel {
        control.cancel.store(true, Ordering::SeqCst);
    }
    if let Ok(mut slot) = control.child.lock() {
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn pause(inner: &Arc<Inner>, notify: &Notify, id: &str) -> Result<(), String> {
    let control = inner
        .controls
        .lock()
        .map_err(|_| "control lock poisoned")?
        .get(id)
        .cloned();
    if let Some(control) = control {
        stop_child(&control, true, false);
        return Ok(());
    }
    if let Some(updated) = update_job(inner, id, |j| {
        if j.status == "queued" || j.status == "downloading" || j.status == "merging" {
            j.status = "paused".to_string();
            j.progress = None;
        }
    }) {
        save_jobs(inner);
        emit_job(notify, &updated);
        emit_queue(notify, inner);
    }
    Ok(())
}

pub fn resume(inner: &Arc<Inner>, notify: &Notify, id: &str) -> Result<(), String> {
    let job = find_job(inner, id).ok_or("Job not found.")?;
    if !["paused", "error", "canceled"].contains(&job.status.as_str()) {
        return Ok(());
    }
    std::fs::create_dir_all(PathBuf::from(&job.work_dir).join("tmp"))
        .map_err(|e| format!("Could not prepare the work folder: {e}"))?;
    if let Some(updated) = update_job(inner, id, |j| {
        j.status = "queued".to_string();
        j.error = None;
        j.progress = None;
        j.attempt += 1;
    }) {
        save_jobs(inner);
        emit_job(notify, &updated);
        emit_queue(notify, inner);
    }
    kick(inner.clone(), notify.clone());
    Ok(())
}

pub fn cancel(inner: &Arc<Inner>, notify: &Notify, id: &str) -> Result<(), String> {
    let control = inner
        .controls
        .lock()
        .map_err(|_| "control lock poisoned")?
        .get(id)
        .cloned();
    if let Some(control) = control {
        stop_child(&control, false, true);
        return Ok(());
    }
    let keep = inner
        .settings
        .lock()
        .map(|s| s.keep_partial_on_cancel)
        .unwrap_or(false);
    let work = find_job(inner, id).map(|j| j.work_dir);
    if !keep {
        if let Some(work) = work {
            let _ = std::fs::remove_dir_all(work);
        }
    }
    if let Some(updated) = update_job(inner, id, |j| {
        j.status = "canceled".to_string();
        j.progress = None;
        j.error = None;
    }) {
        save_jobs(inner);
        emit_job(notify, &updated);
        emit_queue(notify, inner);
    }
    kick(inner.clone(), notify.clone());
    Ok(())
}

pub fn retry(inner: &Arc<Inner>, notify: &Notify, id: &str) -> Result<(), String> {
    let job = find_job(inner, id).ok_or("Job not found.")?;
    if !["error", "canceled"].contains(&job.status.as_str()) {
        return Ok(());
    }
    std::fs::create_dir_all(PathBuf::from(&job.work_dir).join("tmp"))
        .map_err(|e| format!("Could not prepare the work folder: {e}"))?;
    if let Some(updated) = update_job(inner, id, |j| {
        j.status = "queued".to_string();
        j.error = None;
        j.progress = None;
        j.output_path = None;
        j.attempt += 1;
    }) {
        save_jobs(inner);
        emit_job(notify, &updated);
        emit_queue(notify, inner);
    }
    kick(inner.clone(), notify.clone());
    Ok(())
}

pub fn clear_finished(inner: &Arc<Inner>, notify: &Notify) {
    if let Ok(mut jobs) = inner.jobs.lock() {
        jobs.retain(|j| !["done", "error", "canceled"].contains(&j.status.as_str()));
    }
    save_jobs(inner);
    emit_queue(notify, inner);
}

/* ------------------------------------------------------------------ */
/* Headless smoke runner (used by `fetch-smoke`, same helpers as the UI) */
/* ------------------------------------------------------------------ */

pub fn smoke_download(
    url: &str,
    kind: &str,
    selector: &str,
    merge_format: Option<String>,
    audio_format: Option<String>,
    max_height: Option<u32>,
    dest_dir: &Path,
) -> Result<(PathBuf, Vec<String>), String> {
    let mut settings = Settings::default();
    settings.download_dir = dest_dir.to_string_lossy().to_string();
    let id = format!("smoke-{}", uuid::Uuid::new_v4());
    let work = paths::work_root().join(&id);
    std::fs::create_dir_all(work.join("tmp")).map_err(|e| e.to_string())?;

    let job = Job {
        id,
        url: url.to_string(),
        title: "smoke".to_string(),
        thumbnail: None,
        kind: kind.to_string(),
        preset_label: "smoke".to_string(),
        selector: selector.to_string(),
        audio_format,
        merge_format,
        max_height,
        status: "downloading".to_string(),
        progress: None,
        error: None,
        output_path: None,
        work_dir: work.to_string_lossy().to_string(),
        created_at: now_ms(),
        attempt: 1,
    };

    let engine = sidecar::engine_path().ok_or("yt-dlp was not found")?;
    let _ffmpeg = sidecar::resolve("ffmpeg").ok_or("ffmpeg was not found")?;
    let ffprobe = sidecar::resolve("ffprobe").ok_or("ffprobe was not found")?;
    let args = build_download_args(&job, &settings, &work);

    let output = sidecar::command(&engine)
        .args(&args)
        .output()
        .map_err(|e| format!("could not start the engine: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let _ = std::fs::remove_dir_all(&work);
        return Err(humanize(&stderr));
    }

    let files = collect_outputs(&work);
    let probe = match files.first() {
        Some(file) => probe_media(&ffprobe, file)?,
        None => {
            let _ = std::fs::remove_dir_all(&work);
            return Err("no output file was produced".to_string());
        }
    };
    if let Err(reason) = validate(&files, &probe, kind, max_height, false) {
        let _ = std::fs::remove_dir_all(&work);
        return Err(reason);
    }
    let name = files[0]
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".to_string());
    let destination = unique_destination(dest_dir, &name);
    move_output(&files[0], &destination)?;
    let _ = std::fs::remove_dir_all(&work);
    Ok((destination, args))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(video: bool, audio: bool, height: u32) -> Probe {
        let mut streams = Vec::new();
        if video {
            streams.push(ProbeStream {
                codec_type: Some("video".to_string()),
                height: Some(height),
            });
        }
        if audio {
            streams.push(ProbeStream {
                codec_type: Some("audio".to_string()),
                height: None,
            });
        }
        Probe {
            format: Some(ProbeFormat {
                duration: Some("12.5".to_string()),
                format_name: Some("mp4".to_string()),
            }),
            streams: Some(streams),
        }
    }

    fn files(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn accepts_one_merged_video() {
        assert!(validate(&files(&["out.mp4"]), &probe(true, true, 1080), "video", Some(1080), false).is_ok());
    }

    #[test]
    fn rejects_two_unmerged_streams() {
        let error = validate(
            &files(&["t.f394.mp4", "t.f251.webm"]),
            &probe(true, false, 1080),
            "video",
            None,
            false,
        )
        .unwrap_err();
        assert!(error.contains("not merged"));
    }

    #[test]
    fn rejects_taller_than_requested() {
        let error = validate(&files(&["out.mp4"]), &probe(true, true, 2160), "video", Some(1080), false)
            .unwrap_err();
        assert!(error.contains("2160p"));
    }

    #[test]
    fn audio_only_must_not_contain_video() {
        assert!(validate(&files(&["a.mp3"]), &probe(false, true, 0), "audio", None, false).is_ok());
        assert!(validate(&files(&["a.mp3"]), &probe(true, true, 1080), "audio", None, false).is_err());
    }

    #[test]
    fn parses_progress_lines() {
        let progress = parse_progress("PROG|500|1000|NA|123.5|3| 50.0%").unwrap();
        assert_eq!(progress.percent, Some(50.0));
        assert_eq!(progress.total, Some(1000));
        assert!(!progress.indeterminate);
        let unknown = parse_progress("PROG|500|NA|NA|NA|NA|NA").unwrap();
        assert!(unknown.indeterminate);
        assert!(parse_progress("not a progress line").is_none());
    }

    #[test]
    fn ignores_part_files_when_collecting_outputs() {
        let dir = std::env::temp_dir().join(format!("fetch-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("video.mp4"), b"x").unwrap();
        std::fs::write(dir.join("video.mp4.part"), b"x").unwrap();
        std::fs::write(dir.join("video.mp4.ytdl"), b"x").unwrap();
        let found = collect_outputs(&dir);
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("video.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn humanizes_common_errors() {
        assert!(humanize("ERROR: Requested format is not available").contains("not available"));
        assert!(humanize("Sign in to confirm you're not a bot").contains("sign-in"));
        assert!(humanize("ERROR: Unsupported URL: x").contains("not supported"));
    }

    #[test]
    fn humanizes_argparse_errors_instead_of_giving_up() {
        // yt-dlp rejects a bad container before downloading and prints argparse
        // output, which has no "ERROR:" marker and used to become "did not explain why".
        let stderr = "Usage: yt-dlp [OPTIONS] URL [URL...]\n\n\
                      yt-dlp: error: invalid merge output format \"mp3\" given\n";
        let message = humanize(stderr);
        assert!(message.contains("container"), "got {message}");
        assert!(!message.contains("did not explain why"));
    }

    #[test]
    fn falls_back_to_the_last_engine_line() {
        // No tagged error at all: report what the engine said rather than hiding it.
        let message = humanize("WARNING: [TikTok] falling back\nsome unexpected failure\n");
        assert_eq!(message, "some unexpected failure");
    }

    #[test]
    fn only_real_containers_reach_merge_output_format() {
        let settings = Settings::default();
        let work = PathBuf::from("/tmp/fetch-test");
        let mut job = Job {
            id: "j".to_string(),
            url: "https://example.com/v".to_string(),
            title: "test".to_string(),
            thumbnail: None,
            kind: "video".to_string(),
            preset_label: "1080p · MP4 · H.264".to_string(),
            selector: "bv*+ba/b".to_string(),
            audio_format: None,
            merge_format: Some("mp3".to_string()),
            max_height: Some(1080),
            status: "queued".to_string(),
            progress: None,
            error: None,
            output_path: None,
            work_dir: "/tmp/fetch-test-work".to_string(),
            created_at: 0,
            attempt: 0,
        };
        let args = build_download_args(&job, &settings, &work);
        assert!(!args.iter().any(|a| a == "--merge-output-format"));
        job.merge_format = Some("mkv".to_string());
        let args = build_download_args(&job, &settings, &work);
        assert!(args.iter().any(|a| a == "--merge-output-format"));
    }
}
