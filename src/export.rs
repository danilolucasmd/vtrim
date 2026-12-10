use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::marks::Range;

#[derive(Deserialize)]
struct Probe {
    format: Format,
    streams: Vec<Stream>,
}

#[derive(Deserialize)]
struct Format {
    start_time: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Stream {
    index: usize,
    codec_type: String,
    codec_name: String,
    pix_fmt: Option<String>,
    color_range: Option<String>,
    color_space: Option<String>,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    bit_rate: Option<String>,
    disposition: Disposition,
    side_data_list: Vec<SideData>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Disposition {
    attached_pic: u8,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SideData {
    rotation: Option<f64>,
}

struct Frames {
    /// Display-ordered frame times relative to the file start.
    times: Vec<f64>,
    keyframe: Vec<bool>,
    end: f64,
}

impl Frames {
    fn time(&self, i: usize) -> f64 {
        self.times.get(i).copied().unwrap_or(self.end)
    }

    /// Index of the first frame whose midpoint is at or after `t`.
    fn index_at(&self, t: f64) -> usize {
        self.times
            .iter()
            .enumerate()
            .position(|(i, &f)| (f + self.time(i + 1)) / 2.0 >= t)
            .unwrap_or(self.times.len())
    }

    /// A seek target that lands exactly on frame `i`.
    fn seek_to(&self, i: usize) -> f64 {
        let prev = if i == 0 { self.time(0) - 0.02 } else { self.time(i - 1) };
        (self.time(i) - (self.time(i) - prev) / 4.0).max(0.0)
    }

    fn is_key(&self, i: usize) -> bool {
        i >= self.times.len() || self.keyframe[i]
    }
}

enum Part {
    Copy(usize, usize),
    Encode(usize, usize),
}

pub fn export(input: &Path, output: &Path, ranges: &[Range], progress: &dyn Fn(String)) -> Result<(), String> {
    progress("Analyzing".into());
    let probe = probe(input)?;
    let start_time: f64 = probe.format.start_time.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let video = probe
        .streams
        .iter()
        .find(|s| s.codec_type == "video" && s.disposition.attached_pic == 0)
        .ok_or("no video stream")?;
    let audio: Vec<&Stream> = probe.streams.iter().filter(|s| s.codec_type == "audio").collect();
    let duration: f64 = probe.format.duration.as_deref().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let frames = frames(input, video.index, start_time, duration)?;

    let mut segments: Vec<(usize, usize)> = ranges
        .iter()
        .map(|r| (frames.index_at(r.start), frames.index_at(r.end)))
        .filter(|(a, b)| b > a)
        .collect();
    // Touching selections (e.g. after a split) play as one, so cut them as one.
    segments.dedup_by(|next, prev| {
        let touching = next.0 <= prev.1;
        if touching {
            prev.1 = prev.1.max(next.1);
        }
        touching
    });
    if segments.is_empty() {
        return Err("selection contains no frames".into());
    }

    let tmp = TempDir::new()?;
    let smart = matches!(video.codec_name.as_str(), "h264" | "hevc");
    let mut list = String::new();

    if smart {
        let parts = plan(&frames, &segments);
        for (n, part) in parts.iter().enumerate() {
            progress(format!("Cutting video {}/{}", n + 1, parts.len()));
            let file = tmp.0.join(format!("part{n}.ts"));
            let (a, b) = match *part {
                Part::Copy(a, b) => {
                    copy_part(input, video, &frames, a, b, &file)?;
                    (a, b)
                }
                Part::Encode(a, b) => {
                    encode_part(input, video, &frames, a, b, &file)?;
                    (a, b)
                }
            };
            list += &format!("file {}\nduration {:.6}\n", quote(&file), frames.time(b) - frames.time(a));
        }
    } else {
        progress("Re-encoding video".into());
        let file = tmp.0.join("video.mkv");
        reencode_all(input, video, &frames, &segments, &file)?;
        list += &format!("file {}\n", quote(&file));
    }
    let list_path = tmp.0.join("list.txt");
    fs::write(&list_path, list).map_err(|e| e.to_string())?;

    let audio_path = tmp.0.join("audio.mka");
    if !audio.is_empty() {
        progress("Cutting audio".into());
        encode_audio(input, &audio, &frames, &segments, &audio_path)?;
    }

    progress("Writing file".into());
    let mut cmd = ffmpeg();
    if let Some(rot) = video.side_data_list.iter().find_map(|s| s.rotation) {
        cmd.arg("-display_rotation:v:0").arg(format!("{rot}"));
    }
    cmd.args(["-f", "concat", "-safe", "0", "-i"]).arg(&list_path);
    if !audio.is_empty() {
        cmd.arg("-i").arg(&audio_path);
    }
    cmd.arg("-i").arg(input);
    let meta_input = if audio.is_empty() { "1" } else { "2" };
    cmd.args(["-map", "0:v", "-map_metadata", meta_input, "-c", "copy"]);
    if !audio.is_empty() {
        cmd.args(["-map", "1:a"]);
    }
    let ext = output.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if matches!(ext.as_str(), "mp4" | "m4v" | "mov") {
        cmd.args(["-movflags", "+faststart"]);
        if video.codec_name == "hevc" {
            cmd.args(["-tag:v", "hvc1"]);
        }
    }
    cmd.arg(output);
    run(&mut cmd)
}

/// Copies whole GOPs where possible and re-encodes only the partial GOPs at each edge.
fn plan(frames: &Frames, segments: &[(usize, usize)]) -> Vec<Part> {
    let mut parts = Vec::new();
    for &(a, b) in segments {
        let k1 = (a..=b).find(|&i| frames.is_key(i)).unwrap_or(b);
        let k2 = (a..=b).rev().find(|&i| frames.is_key(i)).unwrap_or(a);
        if k1 < k2 {
            if a < k1 {
                parts.push(Part::Encode(a, k1));
            }
            parts.push(Part::Copy(k1, k2));
            if k2 < b {
                parts.push(Part::Encode(k2, b));
            }
        } else {
            parts.push(Part::Encode(a, b));
        }
    }
    parts
}

fn copy_part(input: &Path, video: &Stream, frames: &Frames, a: usize, b: usize, out: &Path) -> Result<(), String> {
    let seek = (frames.time(a) + frames.time(a + 1)) / 2.0;
    let mut cmd = ffmpeg();
    cmd.arg("-ss")
        .arg(format!("{seek:.6}"))
        .arg("-i")
        .arg(input)
        .args(["-map", &format!("0:{}", video.index), "-c", "copy", "-frames:v", &(b - a).to_string()])
        .args(["-avoid_negative_ts", "make_zero", "-f", "mpegts"])
        .arg(out);
    run(&mut cmd)
}

fn encode_part(input: &Path, video: &Stream, frames: &Frames, a: usize, b: usize, out: &Path) -> Result<(), String> {
    let mut cmd = ffmpeg();
    cmd.arg("-noautorotate")
        .arg("-ss")
        .arg(format!("{:.6}", frames.seek_to(a)))
        .arg("-i")
        .arg(input)
        .args(["-map", &format!("0:{}", video.index), "-frames:v", &(b - a).to_string(), "-fps_mode", "passthrough"]);
    encoder_args(&mut cmd, video);
    cmd.args(["-f", "mpegts"]).arg(out);
    run(&mut cmd)
}

fn reencode_all(input: &Path, video: &Stream, frames: &Frames, segments: &[(usize, usize)], out: &Path) -> Result<(), String> {
    let mut graph = String::new();
    for (n, &(a, b)) in segments.iter().enumerate() {
        graph += &format!(
            "[0:{}]trim=start={:.6}:end={:.6},setpts=PTS-STARTPTS[v{n}];",
            video.index,
            frames.seek_to(a),
            frames.seek_to(b)
        );
    }
    for n in 0..segments.len() {
        graph += &format!("[v{n}]");
    }
    graph += &format!("concat=n={}:v=1:a=0[out]", segments.len());
    let mut cmd = ffmpeg();
    cmd.arg("-noautorotate").arg("-i").arg(input).args(["-filter_complex", &graph, "-map", "[out]"]);
    encoder_args(&mut cmd, video);
    cmd.arg(out);
    run(&mut cmd)
}

fn encoder_args(cmd: &mut Command, video: &Stream) {
    let save = &crate::config::get().save;
    let (h264_crf, hevc_crf) = (save.h264_crf.to_string(), save.hevc_crf.to_string());
    match video.codec_name.as_str() {
        "hevc" => cmd.args(["-c:v", "libx265", "-crf", &hevc_crf, "-preset", &save.preset, "-x265-params", "log-level=error"]),
        "vp9" => cmd.args(["-c:v", "libvpx-vp9", "-crf", "24", "-b:v", "0", "-row-mt", "1"]),
        "av1" => cmd.args(["-c:v", "libsvtav1", "-crf", "28", "-preset", "8"]),
        _ => cmd.args(["-c:v", "libx264", "-crf", &h264_crf, "-preset", &save.preset]),
    };
    if let Some(p) = &video.pix_fmt {
        cmd.args(["-pix_fmt", p]);
    }
    for (flag, value) in [
        ("-color_range", &video.color_range),
        ("-colorspace", &video.color_space),
        ("-color_trc", &video.color_transfer),
        ("-color_primaries", &video.color_primaries),
    ] {
        if let Some(v) = value.as_deref().filter(|v| *v != "unknown") {
            cmd.args([flag, v]);
        }
    }
}

fn encode_audio(input: &Path, audio: &[&Stream], frames: &Frames, segments: &[(usize, usize)], out: &Path) -> Result<(), String> {
    let mut graph = String::new();
    for (s, stream) in audio.iter().enumerate() {
        for (n, &(a, b)) in segments.iter().enumerate() {
            graph += &format!(
                "[0:{}]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS[a{s}_{n}];",
                stream.index,
                frames.time(a),
                frames.time(b)
            );
        }
        for n in 0..segments.len() {
            graph += &format!("[a{s}_{n}]");
        }
        graph += &format!("concat=n={}:v=0:a=1[out{s}];", segments.len());
    }
    graph.pop();
    let mut cmd = ffmpeg();
    cmd.arg("-i").arg(input).args(["-filter_complex", &graph]);
    for (s, stream) in audio.iter().enumerate() {
        cmd.args(["-map", &format!("[out{s}]")]);
        let (encoder, lossless) = match stream.codec_name.as_str() {
            "opus" => ("libopus", false),
            "mp3" => ("libmp3lame", false),
            "vorbis" => ("libvorbis", false),
            "ac3" => ("ac3", false),
            "eac3" => ("eac3", false),
            "flac" => ("flac", true),
            c if c.starts_with("pcm_") => (c, true),
            _ => ("aac", false),
        };
        cmd.arg(format!("-c:a:{s}")).arg(encoder);
        if !lossless {
            let rate = stream.bit_rate.as_deref().and_then(|b| b.parse::<u64>().ok()).unwrap_or(192_000);
            cmd.arg(format!("-b:a:{s}")).arg(rate.max(96_000).to_string());
        }
    }
    cmd.arg(out);
    run(&mut cmd)
}

fn probe(input: &Path) -> Result<Probe, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(input)
        .output()
        .map_err(|e| format!("ffprobe: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe output: {e}"))
}

fn frames(input: &Path, index: usize, start_time: f64, duration: f64) -> Result<Frames, String> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", &index.to_string()])
        .args(["-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"])
        .arg(input)
        .output()
        .map_err(|e| format!("ffprobe: {e}"))?;
    let mut list: Vec<(f64, bool)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (pts, flags) = l.split_once(',')?;
            Some((pts.parse::<f64>().ok()? - start_time, flags.contains('K')))
        })
        .collect();
    if list.is_empty() {
        return Err("could not read video frame timestamps".into());
    }
    // Open-GOP keyframes have leading frames that need the previous GOP, so copying can't start there.
    for d in 0..list.len() {
        if list[d].1 {
            let pts = list[d].0;
            let open = list[d + 1..].iter().take_while(|p| !p.1).any(|p| p.0 < pts);
            list[d].1 = !open;
        }
    }
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    let n = list.len();
    let last_gap = if n > 1 { list[n - 1].0 - list[n - 2].0 } else { 0.04 };
    let end = (list[n - 1].0 + last_gap).max(duration.min(list[n - 1].0 + 1.0));
    Ok(Frames {
        times: list.iter().map(|f| f.0).collect(),
        keyframe: list.iter().map(|f| f.1).collect(),
        end,
    })
}

fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-nostdin", "-y"]);
    cmd
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("ffmpeg: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = err.lines().rev().take(3).collect();
    Err(tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
}

fn quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("vtrim-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `clip.mp4` → `clip (1).mp4`, `clip (1).mp4` → `clip (2).mp4`, skipping names that exist.
pub fn sibling_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let (base, mut n) = match stem.strip_suffix(')').and_then(|s| s.rsplit_once(" (")) {
        Some((base, num)) if num.parse::<u32>().is_ok() => (base.to_string(), num.parse::<u32>().unwrap() + 1),
        _ => (stem.clone(), 1),
    };
    loop {
        let candidate = path.with_file_name(format!("{base} ({n}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

pub fn temp_output(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    path.with_file_name(format!(".{stem}.vtrim-tmp{ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// VTRIM_IN=in.mp4 VTRIM_OUT=out.mp4 VTRIM_RANGES="1.3-4.7,9-12.2" cargo test real_export -- --ignored
    #[test]
    #[ignore]
    fn real_export() {
        let input = PathBuf::from(std::env::var("VTRIM_IN").unwrap());
        let output = PathBuf::from(std::env::var("VTRIM_OUT").unwrap());
        let ranges: Vec<Range> = std::env::var("VTRIM_RANGES")
            .unwrap()
            .split(',')
            .map(|r| {
                let (a, b) = r.split_once('-').unwrap();
                Range::new(a.parse().unwrap(), b.parse().unwrap())
            })
            .collect();
        export(&input, &output, &ranges, &|s| eprintln!("{s}")).unwrap();
    }
}
