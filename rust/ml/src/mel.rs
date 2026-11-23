//! Whisper's mel filter bank, computed: librosa's `filters.mel(sr=16000,
//! n_fft=400, n_mels=N)` with Slaney's mel scale and area normalisation —
//! the same numbers as the `mel_filters.npz` OpenAI ships.

/// Hz -> mel (Slaney: linear below 1 kHz, logarithmic above).
fn hz_to_mel(f: f64) -> f64 {
    const F_SP: f64 = 200.0 / 3.0;
    const MIN_LOG_HZ: f64 = 1000.0;
    let min_log_mel = MIN_LOG_HZ / F_SP;
    let logstep = 6.4f64.ln() / 27.0;
    if f < MIN_LOG_HZ { f / F_SP } else { min_log_mel + (f / MIN_LOG_HZ).ln() / logstep }
}

fn mel_to_hz(m: f64) -> f64 {
    const F_SP: f64 = 200.0 / 3.0;
    const MIN_LOG_HZ: f64 = 1000.0;
    let min_log_mel = MIN_LOG_HZ / F_SP;
    let logstep = 6.4f64.ln() / 27.0;
    if m < min_log_mel { m * F_SP } else { MIN_LOG_HZ * (logstep * (m - min_log_mel)).exp() }
}

/// `n_mels` x (n_fft/2 + 1) weights, row-major per mel band (the layout
/// candle's `pcm_to_mel` reads).
pub fn filters(sample_rate: usize, n_fft: usize, n_mels: usize) -> Vec<f32> {
    let bins = n_fft / 2 + 1;
    let fft_freqs: Vec<f64> = (0..bins).map(|i| i as f64 * sample_rate as f64 / n_fft as f64).collect();
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(sample_rate as f64 / 2.0));
    let mel_f: Vec<f64> = (0..n_mels + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (n_mels + 1) as f64)).collect();
    let mut w = vec![0f32; n_mels * bins];
    for m in 0..n_mels {
        let (f0, f1, f2) = (mel_f[m], mel_f[m + 1], mel_f[m + 2]);
        let enorm = 2.0 / (f2 - f0);
        for (k, f) in fft_freqs.iter().enumerate() {
            let lower = (f - f0) / (f1 - f0);
            let upper = (f2 - f) / (f2 - f1);
            w[m * bins + k] = (lower.min(upper).max(0.0) * enorm) as f32;
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mel_scale_round_trips() {
        for f in [0.0, 300.0, 1000.0, 4000.0, 8000.0] {
            assert!((mel_to_hz(hz_to_mel(f)) - f).abs() < 1e-6);
        }
    }
    #[test]
    fn bank_shape_and_known_values() {
        let w = filters(16000, 400, 80);
        assert_eq!(w.len(), 80 * 201);
        // Every band has weight somewhere; none is negative.
        for m in 0..80 {
            assert!(w[m * 201..(m + 1) * 201].iter().any(|x| *x > 0.0), "band {m} empty");
        }
        assert!(w.iter().all(|x| *x >= 0.0));
        // OpenAI's mel_filters.npz (80 bands): band 0 peaks at bin 1 at ~0.02486.
        assert!((w[1] - 0.024_86).abs() < 5e-4, "band 0, bin 1 = {}", w[1]);
    }
}
