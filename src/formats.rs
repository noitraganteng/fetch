//! Turns yt-dlp's raw format list into the choices the picker shows:
//! one row per resolution, one choice per codec family, plus audio presets.

use serde::Deserialize;
use serde_json::Value;

use crate::jobs::VideoInfo;

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct RawFormat {
    pub format_id: String,
    pub ext: Option<String>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub height: Option<f64>,
    pub fps: Option<f64>,
    pub tbr: Option<f64>,
    pub abr: Option<f64>,
    pub filesize: Option<f64>,
    pub filesize_approx: Option<f64>,
    // yt-dlp reports `true`, `false` or the string "maybe".
    pub has_drm: Option<Value>,
    pub url: Option<String>,
    pub dynamic_range: Option<String>,
    pub is_live: Option<bool>,
}

impl RawFormat {
    fn height_px(&self) -> Option<u32> {
        self.height.filter(|h| *h > 0.0).map(|h| h.round() as u32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecFamily {
    H264,
    Av1,
    Vp9,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SizeEstimate {
    pub bytes: Option<f64>,
    pub approx: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormatChoice {
    pub key: String,
    pub kind: &'static str,
    pub height: Option<u32>,
    pub container: String,
    pub codec: String,
    pub codec_family: Option<CodecFamily>,
    pub size_bytes: Option<f64>,
    pub size_approx: bool,
    pub audio_format: Option<String>,
    pub label: String,
    pub selector: String,
    pub merge_format: Option<String>,
    pub badge: Option<String>,
    pub smaller: bool,
}

#[derive(Clone, Debug)]
pub struct FormatGroup {
    pub height: u32,
    pub label: String,
    pub choices: Vec<FormatChoice>,
}

#[derive(Clone, Debug)]
pub struct FormatCatalog {
    pub groups: Vec<FormatGroup>,
    pub audio: Vec<FormatChoice>,
    pub max_height: Option<u32>,
}

/// Formats from the `formats` array of `yt-dlp -J`; malformed entries are skipped.
pub fn raw_formats(formats: &Value) -> Vec<RawFormat> {
    formats
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| serde_json::from_value::<RawFormat>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn codec_family(vcodec: Option<&str>) -> Option<CodecFamily> {
    let v = vcodec?.to_lowercase();
    if v == "none" {
        return None;
    }
    if v.starts_with("avc1") || v.starts_with("h264") {
        Some(CodecFamily::H264)
    } else if v.starts_with("av01") || v.starts_with("av1") {
        Some(CodecFamily::Av1)
    } else if v.starts_with("vp9") || v.starts_with("vp09") {
        Some(CodecFamily::Vp9)
    } else {
        None
    }
}

pub fn codec_name(family: Option<CodecFamily>) -> &'static str {
    match family {
        Some(CodecFamily::H264) => "H.264",
        Some(CodecFamily::Av1) => "AV1",
        Some(CodecFamily::Vp9) => "VP9",
        None => "Unknown",
    }
}

fn normalize_container(ext: Option<&str>) -> String {
    let e = ext.unwrap_or("").to_lowercase();
    match e.as_str() {
        "mp4" | "m4v" | "m4a" => "mp4".into(),
        "webm" => "webm".into(),
        "mkv" => "mkv".into(),
        "mp3" => "mp3".into(),
        "opus" | "ogg" | "oga" => "opus".into(),
        "" => "file".into(),
        _ => e,
    }
}

fn is_none_codec(codec: &Option<String>) -> bool {
    codec.as_deref().map_or(true, |c| c == "none" || c.is_empty())
}

/// Drop storyboards, DRM entries, and anything without a downloadable URL.
pub fn filter_usable(formats: &[RawFormat]) -> Vec<RawFormat> {
    formats
        .iter()
        .filter(|f| {
            if f.url.as_deref().map_or(true, str::is_empty) {
                return false;
            }
            if f.has_drm == Some(Value::Bool(true)) {
                return false;
            }
            if f.ext.as_deref().map(str::to_lowercase).as_deref() == Some("mhtml") {
                return false;
            }
            !(is_none_codec(&f.vcodec) && is_none_codec(&f.acodec))
        })
        .cloned()
        .collect()
}

/// Size fallback chain: filesize, filesize_approx, duration * tbr, unknown.
pub fn estimate_size(f: &RawFormat, duration: Option<f64>) -> SizeEstimate {
    if let Some(size) = f.filesize.filter(|s| *s > 0.0) {
        return SizeEstimate { bytes: Some(size), approx: false };
    }
    if let Some(size) = f.filesize_approx.filter(|s| *s > 0.0) {
        return SizeEstimate { bytes: Some(size), approx: true };
    }
    if let (Some(tbr), Some(d)) = (f.tbr.filter(|t| *t > 0.0), duration.filter(|d| *d > 0.0)) {
        return SizeEstimate { bytes: Some(d * tbr * 1000.0 / 8.0), approx: true };
    }
    SizeEstimate { bytes: None, approx: true }
}

fn combine(a: SizeEstimate, b: Option<SizeEstimate>) -> SizeEstimate {
    match b {
        Some(b) if b.bytes.is_some() => match a.bytes {
            None => b,
            Some(x) => SizeEstimate {
                bytes: Some(x + b.bytes.unwrap_or(0.0)),
                approx: a.approx || b.approx,
            },
        },
        _ => a,
    }
}

fn audio_ext_for_container(container: &str) -> Option<&'static str> {
    match container {
        "mp4" => Some("m4a"),
        "webm" => Some("webm"),
        _ => None,
    }
}

fn native_audio_ext(f: &RawFormat) -> Option<&'static str> {
    match f.ext.as_deref().map(str::to_lowercase).as_deref() {
        Some("m4a") => Some("m4a"),
        Some("webm") => Some("webm"),
        _ => None,
    }
}

pub fn height_label(height: u32) -> String {
    if height >= 4320 {
        format!("{height}p (8K)")
    } else if height >= 2160 {
        format!("{height}p (4K)")
    } else if height >= 1440 {
        format!("{height}p (2K)")
    } else {
        format!("{height}p")
    }
}

fn pick_best_audio<'a>(audios: &[&'a RawFormat], prefer_ext: Option<&str>) -> Option<&'a RawFormat> {
    let score = |f: &RawFormat| {
        let mut s = f.tbr.or(f.abr).unwrap_or(0.0);
        if let Some(prefer) = prefer_ext {
            if f.ext.as_deref().map(str::to_lowercase).as_deref() == Some(prefer) {
                s += 1000.0;
            }
        }
        s
    };
    // First of the highest score wins, like a stable descending sort.
    let mut best: Option<&RawFormat> = None;
    for f in audios {
        if best.map_or(true, |b| score(f) > score(b)) {
            best = Some(f);
        }
    }
    best
}

pub fn build_video_selector(height: u32, family: CodecFamily, audio_ext: Option<&str>) -> String {
    let h = height.max(1);
    // TikTok and several other extractors report `h264`, not `avc1`, so match both.
    let codec_filter = match family {
        CodecFamily::H264 => "[vcodec~='^(avc1|h264)']",
        CodecFamily::Av1 => "[vcodec^=av01]",
        CodecFamily::Vp9 => "[vcodec^=vp9]",
    };
    // Prefer audio that can live in the chosen container; the bare `ba`
    // fallbacks still let yt-dlp degrade instead of failing.
    let audio = match audio_ext {
        Some(ext) => format!("ba[ext={ext}]"),
        None => "ba".to_string(),
    };
    format!("bv*[height<={h}]{codec_filter}+{audio}/bv*[height<={h}]+ba/b[height<={h}]")
}

/// Default audio pairing for a codec family (H.264 goes with M4A).
pub fn default_audio_ext(family: CodecFamily) -> Option<&'static str> {
    (family == CodecFamily::H264).then_some("m4a")
}

pub fn build_audio_selector(audio_format: &str) -> String {
    match audio_format {
        "m4a" => "bestaudio[ext=m4a]/bestaudio/best",
        "opus" => "bestaudio[ext=webm]/bestaudio/best",
        _ => "bestaudio/best",
    }
    .to_string()
}

fn video_badge(f: &RawFormat) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let dr = f.dynamic_range.clone().unwrap_or_default().to_uppercase();
    if !dr.is_empty() && dr != "SDR" {
        parts.push(if dr == "DOLBY VISION" { "Dolby Vision".into() } else { dr });
    }
    if let Some(fps) = f.fps.filter(|fps| *fps >= 50.0) {
        parts.push(format!("{} fps", fps.round()));
    }
    if f.is_live == Some(true) {
        parts.push("Live".into());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub fn build_catalog(info: &VideoInfo) -> FormatCatalog {
    let usable = filter_usable(&raw_formats(&info.formats));
    let duration = info.duration;
    let videos: Vec<&RawFormat> = usable
        .iter()
        .filter(|f| codec_family(f.vcodec.as_deref()).is_some() && f.height_px().is_some())
        .collect();
    let audios: Vec<&RawFormat> = usable
        .iter()
        .filter(|f| is_none_codec(&f.vcodec) && !is_none_codec(&f.acodec))
        .collect();

    let mut heights: Vec<u32> = videos.iter().filter_map(|f| f.height_px()).collect();
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();

    let mut groups = Vec::new();
    for &height in &heights {
        let mut by_family: Vec<(CodecFamily, &RawFormat)> = Vec::new();
        for f in videos.iter().filter(|f| f.height_px() == Some(height)) {
            let fam = codec_family(f.vcodec.as_deref()).expect("filtered above");
            match by_family.iter_mut().find(|(k, _)| *k == fam) {
                Some(slot) => {
                    if f.tbr.unwrap_or(0.0) > slot.1.tbr.unwrap_or(0.0) {
                        slot.1 = f;
                    }
                }
                None => by_family.push((fam, f)),
            }
        }
        let has_h264 = by_family.iter().any(|(k, _)| *k == CodecFamily::H264);
        let mut choices = Vec::new();
        for family in [CodecFamily::H264, CodecFamily::Av1, CodecFamily::Vp9] {
            let Some(&(_, f)) = by_family.iter().find(|(k, _)| *k == family) else {
                continue;
            };
            let progressive = !is_none_codec(&f.acodec);
            let mut container = if family == CodecFamily::H264 {
                "mp4".to_string()
            } else {
                match normalize_container(f.ext.as_deref()).as_str() {
                    "webm" => "webm".to_string(),
                    _ => "mp4".to_string(),
                }
            };
            let preferred = audio_ext_for_container(&container);
            let matching: Vec<&RawFormat> = match preferred {
                Some(ext) => audios.iter().copied().filter(|a| native_audio_ext(a) == Some(ext)).collect(),
                None => Vec::new(),
            };
            let (audio_fmt, audio_ext) = if progressive {
                // Already carries its own audio: nothing to match or merge.
                (None, None)
            } else if !matching.is_empty() {
                (pick_best_audio(&matching, None), preferred)
            } else {
                // The only audio cannot live in this container (TikTok ships
                // mp3, which `--merge-output-format` rejects). MKV muxes anything.
                let a = pick_best_audio(&audios, None);
                if a.is_some() {
                    container = "mkv".to_string();
                }
                (a, None)
            };
            let size = combine(
                estimate_size(f, duration),
                audio_fmt.map(|a| estimate_size(a, duration)),
            );
            let badge = video_badge(f);
            let smaller = family != CodecFamily::H264 && has_h264;
            let mut parts = vec![height_label(height), container.to_uppercase(), codec_name(Some(family)).to_string()];
            if let Some(b) = &badge {
                parts.push(b.clone());
            }
            if smaller {
                parts.push("smaller file".into());
            }
            choices.push(FormatChoice {
                key: format!("v{height}-{family:?}"),
                kind: "video",
                height: Some(height),
                container: container.clone(),
                codec: codec_name(Some(family)).to_string(),
                codec_family: Some(family),
                size_bytes: size.bytes,
                size_approx: size.approx,
                audio_format: None,
                label: parts.join(" · "),
                selector: build_video_selector(height, family, audio_ext),
                merge_format: Some(container),
                badge,
                smaller,
            });
        }
        groups.push(FormatGroup { height, label: height_label(height), choices });
    }

    let presets: [(&str, &str, &str, Option<&str>, &str); 4] = [
        ("audio-mp3", "mp3", "MP3", None, "MP3"),
        ("audio-m4a", "m4a", "AAC", Some("m4a"), "M4A · AAC"),
        ("audio-opus", "opus", "Opus", Some("webm"), "Opus"),
        ("audio-best", "best", "Best available", None, "Best available"),
    ];
    let audio = presets
        .iter()
        .map(|&(key, format, codec, prefer, label)| {
            let size = if format == "best" {
                audios
                    .iter()
                    .map(|f| estimate_size(f, duration))
                    .fold(None::<SizeEstimate>, |best, s| match best {
                        Some(b) if b.bytes.unwrap_or(0.0) >= s.bytes.unwrap_or(0.0) => Some(b),
                        _ => Some(s),
                    })
                    .unwrap_or(SizeEstimate { bytes: None, approx: true })
            } else {
                pick_best_audio(&audios, prefer)
                    .map(|f| estimate_size(f, duration))
                    .unwrap_or(SizeEstimate { bytes: None, approx: true })
            };
            FormatChoice {
                key: key.to_string(),
                kind: "audio",
                height: None,
                container: if format == "best" { "audio".into() } else { format.into() },
                codec: codec.to_string(),
                codec_family: None,
                size_bytes: size.bytes,
                size_approx: size.approx,
                audio_format: Some(format.to_string()),
                label: label.to_string(),
                selector: build_audio_selector(format),
                merge_format: None,
                badge: None,
                smaller: false,
            }
        })
        .collect();

    FormatCatalog { groups, audio, max_height: heights.first().copied() }
}

/// Usable formats for the advanced table, tallest and highest bitrate first.
pub fn advanced_formats(formats: &Value) -> Vec<RawFormat> {
    let mut list = filter_usable(&raw_formats(formats));
    list.sort_by(|a, b| {
        let h = b.height.unwrap_or(0.0).total_cmp(&a.height.unwrap_or(0.0));
        h.then(b.tbr.unwrap_or(0.0).total_cmp(&a.tbr.unwrap_or(0.0)))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fmt(overrides: Value) -> Value {
        let mut base = json!({
            "format_id": "0", "ext": "mp4", "vcodec": "avc1.640028", "acodec": "none",
            "url": "https://example.com/v", "height": 1080, "tbr": 1000
        });
        for (k, v) in overrides.as_object().unwrap() {
            base[k] = v.clone();
        }
        base
    }

    fn raw(overrides: Value) -> RawFormat {
        serde_json::from_value(fmt(overrides)).unwrap()
    }

    fn video(duration: Option<f64>, formats: Vec<Value>) -> VideoInfo {
        VideoInfo {
            id: "x".into(),
            title: "x".into(),
            duration,
            thumbnail: None,
            site: None,
            webpage_url: None,
            is_live: false,
            formats: Value::Array(formats),
        }
    }

    fn sample() -> VideoInfo {
        video(
            Some(100.0),
            vec![
                fmt(json!({"format_id": "137", "height": 1080, "vcodec": "avc1.640028", "filesize": 40_000_000})),
                fmt(json!({"format_id": "399", "height": 1080, "vcodec": "av01.0.08M.08", "filesize_approx": 30_000_000, "ext": "mp4"})),
                fmt(json!({"format_id": "248", "height": 1080, "vcodec": "vp9", "tbr": 800, "ext": "webm"})),
                fmt(json!({"format_id": "136", "height": 720, "vcodec": "avc1.4d401f", "tbr": 500})),
                fmt(json!({"format_id": "140", "height": null, "vcodec": "none", "acodec": "mp4a.40.2", "abr": 128, "ext": "m4a", "filesize": 1_600_000})),
                fmt(json!({"format_id": "251", "height": null, "vcodec": "none", "acodec": "opus", "abr": 160, "ext": "webm", "filesize": 2_000_000})),
                fmt(json!({"format_id": "sb0", "ext": "mhtml", "vcodec": "none", "acodec": "none", "url": "https://example.com/sb"})),
                fmt(json!({"format_id": "drm", "has_drm": true})),
                fmt(json!({"format_id": "nourl", "url": null})),
            ],
        )
    }

    fn audio251() -> Value {
        fmt(json!({"format_id": "251", "height": null, "vcodec": "none", "acodec": "opus", "ext": "webm", "abr": 160, "tbr": 160}))
    }
    fn audio140() -> Value {
        fmt(json!({"format_id": "140", "height": null, "vcodec": "none", "acodec": "mp4a.40.2", "ext": "m4a", "abr": 128, "tbr": 128}))
    }

    fn choice(catalog: &FormatCatalog, family: CodecFamily) -> FormatChoice {
        catalog.groups[0].choices.iter().find(|c| c.codec_family == Some(family)).unwrap().clone()
    }

    #[test]
    fn size_prefers_exact_filesize() {
        let s = estimate_size(&raw(json!({"filesize": 1234, "filesize_approx": 9999, "tbr": 50})), Some(100.0));
        assert_eq!(s, SizeEstimate { bytes: Some(1234.0), approx: false });
    }

    #[test]
    fn size_falls_back_to_approx() {
        let s = estimate_size(&raw(json!({"filesize": null, "filesize_approx": 4321})), Some(100.0));
        assert_eq!(s, SizeEstimate { bytes: Some(4321.0), approx: true });
    }

    #[test]
    fn size_estimates_from_duration_and_tbr() {
        let s = estimate_size(&raw(json!({"tbr": 800})), Some(10.0));
        assert_eq!(s, SizeEstimate { bytes: Some(1_000_000.0), approx: true });
    }

    #[test]
    fn size_unknown_when_nothing_available() {
        let s = estimate_size(&raw(json!({"tbr": null})), Some(10.0));
        assert_eq!(s, SizeEstimate { bytes: None, approx: true });
        assert_eq!(estimate_size(&raw(json!({"tbr": 800})), None).bytes, None);
    }

    #[test]
    fn drops_storyboards_drm_and_urlless() {
        let ids: Vec<String> = filter_usable(&raw_formats(&sample().formats)).into_iter().map(|f| f.format_id).collect();
        for bad in ["sb0", "drm", "nourl"] {
            assert!(!ids.contains(&bad.to_string()), "{bad} kept");
        }
    }

    #[test]
    fn groups_by_resolution_one_choice_per_family() {
        let c = build_catalog(&sample());
        assert_eq!(c.groups.iter().map(|g| g.height).collect::<Vec<_>>(), vec![1080, 720]);
        assert_eq!(
            c.groups[0].choices.iter().map(|x| x.codec_family.unwrap()).collect::<Vec<_>>(),
            vec![CodecFamily::H264, CodecFamily::Av1, CodecFamily::Vp9]
        );
        assert_eq!(c.groups[1].choices.len(), 1);
        assert_eq!(c.max_height, Some(1080));
    }

    #[test]
    fn marks_alternatives_as_smaller() {
        let c = build_catalog(&sample());
        assert!(!c.groups[0].choices[0].smaller);
        assert!(c.groups[0].choices[1].smaller);
        assert!(c.groups[0].choices[1].label.contains("smaller file"));
    }

    #[test]
    fn adds_video_and_audio_sizes() {
        let c = build_catalog(&sample());
        assert_eq!(c.groups[0].choices[0].size_bytes, Some(41_600_000.0));
    }

    #[test]
    fn video_only_catalog_without_sizes() {
        let c = build_catalog(&video(None, vec![fmt(json!({"format_id": "v1", "height": 720, "vcodec": "avc1.4d401f", "tbr": null}))]));
        assert_eq!(c.groups[0].choices[0].size_bytes, None);
        assert_eq!(c.audio.len(), 4);
    }

    #[test]
    fn av1_in_mp4_pairs_with_m4a() {
        let c = build_catalog(&video(Some(600.0), vec![
            fmt(json!({"format_id": "399", "height": 1080, "vcodec": "av01.0.08M.08", "ext": "mp4"})),
            audio251(), audio140(),
        ]));
        let x = choice(&c, CodecFamily::Av1);
        assert!(x.selector.contains("ba[ext=m4a]") && !x.selector.contains("ba[ext=webm]"));
        assert_eq!((x.container.as_str(), x.merge_format.as_deref()), ("mp4", Some("mp4")));
    }

    #[test]
    fn vp9_in_webm_pairs_with_webm() {
        let c = build_catalog(&video(Some(600.0), vec![
            fmt(json!({"format_id": "248", "height": 1080, "vcodec": "vp9", "ext": "webm"})),
            audio251(), audio140(),
        ]));
        let x = choice(&c, CodecFamily::Vp9);
        assert!(x.selector.contains("ba[ext=webm]") && !x.selector.contains("ba[ext=m4a]"));
        assert_eq!((x.container.as_str(), x.merge_format.as_deref()), ("webm", Some("webm")));
    }

    #[test]
    fn falls_back_to_mkv_when_no_audio_fits() {
        let c = build_catalog(&video(Some(600.0), vec![
            fmt(json!({"format_id": "399", "height": 1080, "vcodec": "av01.0.08M.08", "ext": "mp4"})),
            audio251(),
        ]));
        let x = choice(&c, CodecFamily::Av1);
        assert_eq!((x.container.as_str(), x.merge_format.as_deref()), ("mkv", Some("mkv")));
        assert!(!x.selector.contains("ba[ext="));
    }

    #[test]
    fn never_merges_into_audio_container() {
        let c = build_catalog(&video(Some(9.0), vec![
            fmt(json!({"format_id": "h264_720p", "height": 1280, "vcodec": "h264", "acodec": "aac", "ext": "mp4", "filesize": 1_115_776})),
            fmt(json!({"format_id": "bytevc1", "height": 1280, "vcodec": "h265", "acodec": "aac", "ext": "mp4"})),
            fmt(json!({"format_id": "audio", "height": null, "vcodec": "none", "acodec": "mp3", "ext": "mp3", "url": "https://example.com/a.mp3"})),
        ]));
        let x = choice(&c, CodecFamily::H264);
        assert!(["mp4", "webm", "mkv"].contains(&x.merge_format.as_deref().unwrap()));
        assert_eq!(x.size_bytes, Some(1_115_776.0));
    }

    #[test]
    fn video_only_h264_with_mp3_uses_mkv() {
        let c = build_catalog(&video(Some(30.0), vec![
            fmt(json!({"format_id": "v", "height": 720, "vcodec": "avc1.4d401f", "acodec": "none"})),
            fmt(json!({"format_id": "audio", "height": null, "vcodec": "none", "acodec": "mp3", "ext": "mp3", "tbr": 128})),
        ]));
        let x = choice(&c, CodecFamily::H264);
        assert_eq!(x.merge_format.as_deref(), Some("mkv"));
        assert!(x.label.contains("MKV"));
    }

    #[test]
    fn selectors() {
        assert_eq!(
            build_video_selector(1080, CodecFamily::H264, default_audio_ext(CodecFamily::H264)),
            "bv*[height<=1080][vcodec~='^(avc1|h264)']+ba[ext=m4a]/bv*[height<=1080]+ba/b[height<=1080]"
        );
        assert!(build_video_selector(720, CodecFamily::Av1, None).contains("[vcodec^=av01]"));
        assert!(build_video_selector(720, CodecFamily::Vp9, None).contains("[vcodec^=vp9]"));
        assert_eq!(build_audio_selector("m4a"), "bestaudio[ext=m4a]/bestaudio/best");
        assert_eq!(build_audio_selector("opus"), "bestaudio[ext=webm]/bestaudio/best");
        assert_eq!(build_audio_selector("best"), "bestaudio/best");
    }

    #[test]
    fn audio_presets_carry_encoder() {
        let c = build_catalog(&sample());
        let m4a = c.audio.iter().find(|a| a.key == "audio-m4a").unwrap();
        assert_eq!(m4a.audio_format.as_deref(), Some("m4a"));
        assert_eq!(m4a.label, "M4A · AAC");
        assert_eq!(c.audio.iter().find(|a| a.key == "audio-best").unwrap().audio_format.as_deref(), Some("best"));
    }

    #[test]
    fn maps_codec_families() {
        assert_eq!(codec_family(Some("avc1.640028")), Some(CodecFamily::H264));
        assert_eq!(codec_family(Some("av01.0.08M.08")), Some(CodecFamily::Av1));
        assert_eq!(codec_family(Some("vp9")), Some(CodecFamily::Vp9));
        assert_eq!(codec_family(Some("none")), None);
    }

    #[test]
    fn real_dash_response() {
        // Trimmed from a real `yt-dlp -J` of the Akamai BBB DASH manifest.
        let value: Value = serde_json::from_str(include_str!("../tests/fixtures/dash-bbb.trimmed.json")).unwrap();
        let info = VideoInfo {
            id: "bbb".into(),
            title: "bbb".into(),
            duration: value.get("duration").and_then(Value::as_f64),
            thumbnail: None,
            site: None,
            webpage_url: None,
            is_live: false,
            formats: value["formats"].clone(),
        };
        let c = build_catalog(&info);
        assert_eq!(c.groups.iter().map(|g| g.height).collect::<Vec<_>>(), vec![2160, 1080, 720, 576, 432, 360, 270, 180]);
        assert!(c.groups.iter().all(|g| g.choices.len() == 1 && g.choices[0].codec_family == Some(CodecFamily::H264)));
        let x = &c.groups[1].choices[0];
        assert_eq!(x.size_bytes, None);
        assert_eq!(
            x.selector,
            "bv*[height<=1080][vcodec~='^(avc1|h264)']+ba[ext=m4a]/bv*[height<=1080]+ba/b[height<=1080]"
        );
        assert_eq!(x.merge_format.as_deref(), Some("mp4"));
        assert_eq!(c.audio.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), vec!["audio-mp3", "audio-m4a", "audio-opus", "audio-best"]);
    }
}
