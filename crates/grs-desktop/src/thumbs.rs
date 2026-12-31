use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use grs_thumb::{ThumbEngine, ThumbVariant};

const MAX_GRID_GPU_TEXTURES: usize = 320;
const MAX_PREVIEW_GPU_TEXTURES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TexKey {
    path: PathBuf,
    variant: u8,
}

struct DecodedThumb {
    key: TexKey,
    image: Option<ColorImage>,
}

/// Non-blocking GPU texture manager fed by 12-thread `grs-thumb` (`rayon` + `redb`).
pub struct ThumbTextureManager {
    engine: Arc<ThumbEngine>,
    tx: Sender<DecodedThumb>,
    rx: Receiver<DecodedThumb>,
    grid_textures: HashMap<TexKey, TextureHandle>,
    grid_order: VecDeque<TexKey>,
    preview_textures: HashMap<TexKey, TextureHandle>,
    preview_order: VecDeque<TexKey>,
    in_flight: HashSet<TexKey>,
    failed: HashSet<TexKey>,
}

impl ThumbTextureManager {
    pub fn new(engine: Arc<ThumbEngine>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            engine,
            tx,
            rx,
            grid_textures: HashMap::new(),
            grid_order: VecDeque::new(),
            preview_textures: HashMap::new(),
            preview_order: VecDeque::new(),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
        }
    }

    pub fn engine(&self) -> &Arc<ThumbEngine> {
        &self.engine
    }

    /// Drain newly decoded thumbnails from background threads and upload directly to GPU.
    pub fn poll_uploads(&mut self, ctx: &Context) {
        let mut uploaded = 0usize;
        while uploaded < 24 {
            let Ok(item) = self.rx.try_recv() else {
                break;
            };
            self.in_flight.remove(&item.key);
            if let Some(color_img) = item.image {
                let name = format!("grs-tex:{}:{}", item.key.variant, item.key.path.display());
                let handle = ctx.load_texture(name, color_img, TextureOptions::LINEAR);
                if item.key.variant == ThumbVariant::Preview.cache_tag() {
                    self.preview_textures.insert(item.key.clone(), handle);
                    self.preview_order.push_back(item.key);
                    while self.preview_order.len() > MAX_PREVIEW_GPU_TEXTURES {
                        if let Some(old) = self.preview_order.pop_front() {
                            self.preview_textures.remove(&old);
                        }
                    }
                } else {
                    self.grid_textures.insert(item.key.clone(), handle);
                    self.grid_order.push_back(item.key);
                    while self.grid_order.len() > MAX_GRID_GPU_TEXTURES {
                        if let Some(old) = self.grid_order.pop_front() {
                            self.grid_textures.remove(&old);
                        }
                    }
                }
                uploaded += 1;
            } else {
                self.failed.insert(item.key);
            }
        }
    }

    /// Returns cached GPU texture handle or enqueues an async `rayon` decode (never blocks UI).
    pub fn get_or_request(
        &mut self,
        ctx: &Context,
        path: &Path,
        variant: ThumbVariant,
    ) -> Option<&TextureHandle> {
        let key = TexKey {
            path: path.to_path_buf(),
            variant: variant.cache_tag(),
        };
        let is_preview = variant == ThumbVariant::Preview;
        let has = if is_preview {
            self.preview_textures.contains_key(&key)
        } else {
            self.grid_textures.contains_key(&key)
        };
        if has {
            return if is_preview {
                self.preview_textures.get(&key)
            } else {
                self.grid_textures.get(&key)
            };
        }
        if !self.in_flight.contains(&key) && !self.failed.contains(&key) {
            self.in_flight.insert(key.clone());
            let engine = Arc::clone(&self.engine);
            let tx = self.tx.clone();
            let ctx = ctx.clone();
            let path_buf = path.to_path_buf();
            rayon::spawn(move || {
                let decoded = engine
                    .get_or_generate(&path_buf, variant)
                    .ok()
                    .and_then(|bytes| decode_jpeg_to_color_image(&bytes));
                let _ = tx.send(DecodedThumb {
                    key,
                    image: decoded,
                });
                ctx.request_repaint();
            });
        }
        None
    }

    pub fn clear_gpu(&mut self) {
        self.grid_textures.clear();
        self.grid_order.clear();
        self.preview_textures.clear();
        self.preview_order.clear();
        self.failed.clear();
    }
}

fn decode_jpeg_to_color_image(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    Some(ColorImage::from_rgb([w as usize, h as usize], rgb.as_raw()))
}
