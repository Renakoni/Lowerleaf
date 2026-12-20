//! Keep distant pages at their original resolution after dropping the texture.
use eframe::egui::{Color32, ColorImage, Vec2};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    sync::{Arc, Mutex, mpsc},
    thread,
};

struct Packed {
    size: [usize; 2],
    source_size: Vec2,
    data: Box<[u8]>,
}

impl Packed {
    fn encode(image: &ColorImage) -> Option<Self> {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(image.as_raw()).ok()?;
        Some(Self {
            size: image.size,
            source_size: image.source_size,
            data: encoder.finish().ok()?.into_boxed_slice(),
        })
    }

    fn decode(self) -> Option<ColorImage> {
        let mut image = ColorImage::filled(self.size, Color32::TRANSPARENT);
        image.source_size = self.source_size;
        DeflateDecoder::new(&*self.data)
            .read_exact(image.as_raw_mut())
            .ok()?;
        Some(image)
    }
}

#[derive(Default)]
pub(super) struct PackedPages(Mutex<VecDeque<(usize, Packed)>>);

impl PackedPages {
    fn insert(&self, page: usize, image: Packed, budget: usize) {
        if image.data.len() > budget {
            return;
        }
        let mut pages = self.0.lock().unwrap();
        pages.retain(|(n, _)| *n != page);
        let mut bytes = image.data.len() + pages.iter().map(|(_, p)| p.data.len()).sum::<usize>();
        while bytes > budget {
            bytes -= pages.pop_front().unwrap().1.data.len();
        }
        pages.push_back((page, image));
    }

    pub(super) fn take(&self, page: usize) -> Option<ColorImage> {
        let mut pages = self.0.lock().unwrap();
        let index = pages.iter().position(|(n, _)| *n == page)?;
        let (_, image) = pages.remove(index)?;
        drop(pages);
        image.decode()
    }
}

pub(super) struct Pack {
    pub store: Arc<PackedPages>,
    pub page: usize,
    pub pixels: Arc<ColorImage>,
    pub budget: usize,
}

// Bound the number of raw images in transit. A busy encoder just loses a
// caching opportunity. Its destination belongs to the evicted page's edition.
pub(super) fn start() -> mpsc::SyncSender<Pack> {
    let (send, jobs) = mpsc::sync_channel::<Pack>(1);
    thread::spawn(move || {
        for job in jobs {
            if let Some(image) = Packed::encode(&job.pixels) {
                job.store.insert(job.page, image, job.budget);
            }
        }
    });
    send
}

#[test]
fn packed_pages_keep_the_exact_pixels_and_evict_by_bytes() {
    let mut image = ColorImage::filled([33, 29], Color32::WHITE);
    image.source_size = Vec2::new(66.0, 58.0);
    image[(1, 2)] = Color32::from_rgba_premultiplied(20, 10, 30, 40);
    let encode = || Packed::encode(&image).unwrap();
    let budget = encode().data.len();
    let pages = PackedPages::default();
    pages.insert(1, encode(), budget);
    pages.insert(2, encode(), budget);
    assert!(pages.take(1).is_none());
    assert!(pages.take(2).unwrap() == image);
    assert!(pages.take(2).is_none());
    pages.insert(3, encode(), budget - 1);
    assert!(pages.take(3).is_none());
}
