//! Tier 1 DSP blocks: high-pass, slow peak-aware gain normaliser, lookahead
//! limiter, and a delay line for latency compensation.
//!
//! Scope note: pipeline steps 4 (VAD-gated mixer) and 5 (spectral floor) from
//! PLAN.md are NOT implemented here. They are Task 2. This crate exists so the
//! measurement harness has something honest to measure.

/// 2nd-order RBJ biquad. Used as a high-pass to remove DC and handling rumble
/// before the model sees it.
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    pub fn highpass(sr: f32, freq: f32, q: f32) -> Self {
        let w0 = 2.0 * std::f32::consts::PI * freq / sr;
        let cosw = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + cosw) / 2.0) / a0,
            b1: (-(1.0 + cosw)) / a0,
            b2: ((1.0 + cosw) / 2.0) / a0,
            a1: (-2.0 * cosw) / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

#[inline]
pub fn rms_dbfs(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return -120.0;
    }
    let sum: f32 = frame.iter().map(|x| x * x).sum();
    let rms = (sum / frame.len() as f32).sqrt();
    20.0 * rms.max(1e-12).log10()
}

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline]
pub fn peak_dbfs(frame: &[f32]) -> f32 {
    let p = frame.iter().fold(0.0f32, |a, x| a.max(x.abs()));
    20.0 * p.max(1e-12).log10()
}

/// Slow, peak-aware level normaliser.
///
/// Deliberately slow: it must not pump between words or fight the call app's
/// own AGC. Freezes on silence so it does not wind gain up into a noise floor.
/// The peak safety net is the limiter below, not this stage.
pub struct GainNormalizer {
    target_rms_db: f32,
    gain_db: f32,
    attack_db_per_s: f32,
    release_db_per_s: f32,
    min_db: f32,
    max_db: f32,
    silence_db: f32,
    applied: f32,
}

impl GainNormalizer {
    pub fn new(target_rms_db: f32) -> Self {
        Self {
            target_rms_db,
            gain_db: 0.0,
            attack_db_per_s: 6.0,   // reducing gain
            release_db_per_s: 1.5,  // increasing gain
            min_db: -12.0,
            max_db: 18.0,
            silence_db: -60.0,
            applied: 1.0,
        }
    }

    /// Feed one frame's samples (pre-gain). Returns linear gain to apply.
    pub fn update(&mut self, frame: &[f32], dt: f32) -> f32 {
        let rms = rms_dbfs(frame);
        if rms < self.silence_db {
            return db_to_lin(self.gain_db);
        }
        let want = (self.target_rms_db - rms).clamp(self.min_db, self.max_db);
        let rate = if want < self.gain_db {
            self.attack_db_per_s
        } else {
            self.release_db_per_s
        };
        let max_step = rate * dt;
        self.gain_db += (want - self.gain_db).clamp(-max_step, max_step);
        db_to_lin(self.gain_db)
    }

    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// Compute this frame's target gain and apply it with a **per-sample ramp**
    /// from the previously applied gain.
    ///
    /// The ramp is not cosmetic: applying a constant gain per frame puts a step
    /// discontinuity at every hop boundary, which a downstream STFT (the model)
    /// turns into broadband splatter. Measured as a 2.7 dB SI-SDR loss against
    /// the model alone.
    pub fn apply_ramped(&mut self, buf: &mut [f32], dt: f32) {
        let g_to = self.update(buf, dt);
        let g_from = self.applied;
        let n = buf.len().max(1) as f32;
        for (i, s) in buf.iter_mut().enumerate() {
            let t = (i as f32 + 1.0) / n;
            let g = g_from + (g_to - g_from) * t;
            *s *= g;
        }
        self.applied = g_to;
    }
}

/// One-frame-lookahead peak limiter.
///
/// Known limitation: sample-peak detection, not true peak (needs oversampling
/// for inter-sample peaks). Documented in PLAN.md as the -3 dBFS ceiling; the
/// difference matters for lossy-codec overshoot, so treat this as provisional.
pub struct LookaheadLimiter {
    threshold: f32,
    gain: f32,
    release_coef: f32,
    carry: Vec<f32>,
    primed: bool,
    last_reduction_db: f32,
}

impl LookaheadLimiter {
    pub fn new(threshold_dbfs: f32, release_ms: f32, frame_len: usize, dt: f32) -> Self {
        Self {
            threshold: db_to_lin(threshold_dbfs),
            gain: 1.0,
            release_coef: (1.0 - (-dt / (release_ms / 1000.0)).exp()).clamp(0.0, 1.0),
            carry: vec![0.0; frame_len],
            primed: false,
            last_reduction_db: 0.0,
        }
    }

    /// Push one frame; if a frame is ready to leave, write it into `out` and
    /// return true. `out` must be the same length as `frame`.
    pub fn push(&mut self, frame: &[f32], out: &mut [f32]) -> bool {
        debug_assert_eq!(frame.len(), self.carry.len());
        debug_assert_eq!(out.len(), frame.len());

        let peak_now = frame.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        let g_need = if peak_now > self.threshold {
            self.threshold / peak_now
        } else {
            1.0
        };
        // Attack is instant because we already know this frame before emitting
        // the previous one; release returns to unity slowly.
        let g_prev = self.gain;
        if g_need < self.gain {
            self.gain = g_need;
        } else {
            self.gain += (1.0f32.min(g_need) - self.gain) * self.release_coef;
        }

        if !self.primed {
            self.carry.copy_from_slice(frame);
            self.primed = true;
            return false;
        }

        // Ramp between the previous frame's gain and this one so a gain change
        // never steps mid-signal.
        let n = out.len();
        for i in 0..n {
            let t = i as f32 / n as f32;
            let g = g_prev + (self.gain - g_prev) * t;
            out[i] = self.carry[i] * g;
        }
        self.last_reduction_db = -20.0 * self.gain.max(1e-6).log10();
        self.carry.copy_from_slice(frame);
        true
    }

    /// Flush the final held frame (called at end of stream).
    pub fn flush(&mut self, out: &mut [f32]) {
        for (o, c) in out.iter_mut().zip(self.carry.iter()) {
            *o = c * self.gain;
        }
        self.primed = false;
    }

    pub fn reduction_db(&self) -> f32 {
        self.last_reduction_db
    }
}
