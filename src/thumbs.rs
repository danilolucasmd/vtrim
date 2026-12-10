use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

/// (zoom level, cell index)
pub type Key = (u32, u64);

struct Job {
    generation: u64,
    key: Key,
    time: f64,
    path: PathBuf,
    size: [usize; 2],
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    in_flight: HashSet<(u64, Key)>,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

enum Slot {
    Ready(TextureHandle),
    Failed,
}

pub struct Thumbs {
    generation: u64,
    path: Option<PathBuf>,
    size: [usize; 2],
    cache: HashMap<Key, Slot>,
    shared: Shared,
    rx: Receiver<(u64, Key, Option<ColorImage>)>,
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let shared: Shared = Arc::default();
        let (tx, rx) = channel();
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
        for _ in 0..workers {
            let shared = shared.clone();
            let tx = tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || worker(shared, tx, ctx));
        }
        Thumbs { generation: 0, path: None, size: [0, 0], cache: HashMap::new(), shared, rx }
    }

    pub fn reset(&mut self, path: Option<PathBuf>, size: [usize; 2]) {
        self.generation += 1;
        self.path = path;
        self.size = size;
        self.cache.clear();
        self.shared.0.lock().unwrap().jobs.clear();
    }

    pub fn size(&self) -> [usize; 2] {
        self.size
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((generation, key, image)) = self.rx.try_recv() {
            self.shared.0.lock().unwrap().in_flight.remove(&(generation, key));
            if generation != self.generation {
                continue;
            }
            let slot = match image {
                Some(img) => Slot::Ready(ctx.load_texture(format!("thumb-{key:?}"), img, TextureOptions::LINEAR)),
                None => Slot::Failed,
            };
            self.cache.insert(key, slot);
        }
    }

    pub fn get(&self, key: Key) -> Option<&TextureHandle> {
        match self.cache.get(&key) {
            Some(Slot::Ready(t)) => Some(t),
            _ => None,
        }
    }

    /// Replaces the pending queue with `wanted`, in priority order.
    pub fn request(&mut self, wanted: &[(Key, f64)]) {
        let Some(path) = &self.path else { return };
        if self.size[0] == 0 {
            return;
        }
        let (lock, cvar) = &*self.shared;
        let mut q = lock.lock().unwrap();
        q.jobs = wanted
            .iter()
            .filter(|(k, _)| !self.cache.contains_key(k) && !q.in_flight.contains(&(self.generation, *k)))
            .rev()
            .map(|&(key, time)| Job { generation: self.generation, key, time, path: path.clone(), size: self.size })
            .collect();
        if !q.jobs.is_empty() {
            cvar.notify_all();
        }
    }
}

fn worker(shared: Shared, tx: Sender<(u64, Key, Option<ColorImage>)>, ctx: egui::Context) {
    let (lock, cvar) = &*shared;
    loop {
        let job = {
            let mut q = lock.lock().unwrap();
            loop {
                if let Some(job) = q.jobs.pop() {
                    q.in_flight.insert((job.generation, job.key));
                    break job;
                }
                q = cvar.wait(q).unwrap();
            }
        };
        let image = extract(&job);
        if tx.send((job.generation, job.key, image)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn extract(job: &Job) -> Option<ColorImage> {
    let [w, h] = job.size;
    let filter = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}");
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-ss"])
        .arg(format!("{:.3}", job.time.max(0.0)))
        .arg("-i")
        .arg(&job.path)
        .args(["-frames:v", "1", "-an", "-sn", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (out.stdout.len() == w * h * 4).then(|| ColorImage::from_rgba_unmultiplied([w, h], &out.stdout))
}
