//! Nyxframe's local AI, in Rust: [candle](https://github.com/huggingface/candle)
//! on the CPU, no Python, no outside service.
//!
//! * [`whisper`]: speech to text with timestamps (auto captions as WebVTT,
//!   searchable transcripts), language detected per video.
//! * [`clip`]: image and text embeddings in one space, so a typed phrase
//!   finds pictures and video posters by what they show.
//! * [`mel`]: Whisper's mel filter bank, computed (no binary blob).
//!
//! Model files are fetched by the server into `<uploads>/_models/` (see
//! [`WHISPER_FILES`], [`CLIP_FILES`]). Inference runs on a niced rayon pool
//! ([`init_threads`]) so it never competes with requests or encodes.

pub mod clip;
pub mod mel;
pub mod whisper;
pub mod whisper_model;

/// Files a model needs: (file name, URLs to try in order).
pub type ModelFiles = &'static [(&'static str, &'static [&'static str])];

/// openai/whisper-base (multilingual, 74 M parameters, ~290 MB).
pub const WHISPER_FILES: ModelFiles = &[
    ("config.json", &["https://huggingface.co/openai/whisper-base/resolve/main/config.json"]),
    ("tokenizer.json", &["https://huggingface.co/openai/whisper-base/resolve/main/tokenizer.json"]),
    ("model.safetensors", &["https://huggingface.co/openai/whisper-base/resolve/main/model.safetensors", "https://huggingface.co/openai/whisper-base/resolve/refs%2Fpr%2F22/model.safetensors"]),
];

/// openai/clip-vit-base-patch32 (151 M parameters, ~600 MB; the text side
/// alone is loaded for searches).
pub const CLIP_FILES: ModelFiles = &[
    ("tokenizer.json", &["https://huggingface.co/openai/clip-vit-base-patch32/resolve/main/tokenizer.json", "https://huggingface.co/openai/clip-vit-base-patch32/resolve/refs%2Fpr%2F15/tokenizer.json"]),
    ("model.safetensors", &["https://huggingface.co/openai/clip-vit-base-patch32/resolve/main/model.safetensors", "https://huggingface.co/openai/clip-vit-base-patch32/resolve/refs%2Fpr%2F15/model.safetensors"]),
];

/// Builds the global rayon pool candle's matrix kernels use: `threads`
/// workers, each at nice 15 and SCHED_IDLE (on Linux both calls set the
/// calling thread), so a transcription only takes otherwise idle CPU.
/// Call once before the first model loads; later calls do nothing.
pub fn init_threads(threads: usize) {
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.max(1))
        .thread_name(|i| format!("nyx-ml-{i}"))
        .start_handler(|_| unsafe {
            libc::setpriority(libc::PRIO_PROCESS, 0, 15);
            // SCHED_IDLE as well: the thread only runs when a core would
            // otherwise sit idle (nice 15 alone still took a real share).
            #[cfg(target_os = "linux")]
            {
                // The raw syscall: musl's sched_setscheduler() is a stub that
                // returns ENOSYS. Zeroed: musl's sched_param has extra fields.
                let p: libc::sched_param = std::mem::zeroed();
                libc::syscall(libc::SYS_sched_setscheduler, 0, libc::SCHED_IDLE, &p as *const libc::sched_param);
            }
        })
        .build_global();
}

/// L2-normalises in place (cosine similarity is then a dot product).
pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

/// Dot product of two equal-length vectors.
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Little-endian f32 bytes (database storage) and back.
pub fn to_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn from_bytes(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bytes_round_trip_and_cosine() {
        let mut a = vec![3.0, 4.0];
        normalize(&mut a);
        assert!((a[0] - 0.6).abs() < 1e-6 && (a[1] - 0.8).abs() < 1e-6);
        assert_eq!(from_bytes(&to_bytes(&a)), a);
        assert!((dot(&a, &a) - 1.0).abs() < 1e-6);
    }
}
