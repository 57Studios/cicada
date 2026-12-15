//! ns-core — Tier 1 noise suppressor, process-boundary PCM filter.
//!
//! Protocol (PLAN.md §3): raw interleaved `f32` LE on stdin, same on stdout.
//! `--stats-fd N` emits one JSON line per second of audio.
//!
//! Pipeline, in this order (see README for why the gain stage is *after* the
//! model, which is a correction to PLAN.md §3):
//!
//!   high-pass -> DFN3 -> ramped gain -> limiter -> out
//!
//! Steps 4 (VAD mixer) and 5 (spectral floor) are Task 2 and are NOT here.

mod dsp;

#[cfg(unix)]
use std::fs::File;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::io::FromRawFd;
use std::time::Instant;

use df::tract::{DfParams, DfTract, ReduceMask, RuntimeParams};
use ndarray::Array2;

use dsp::{peak_dbfs, Biquad, GainNormalizer, LookaheadLimiter};

const USAGE: &str = "\
ns-core — Tier 1 noise suppressor over stdio

USAGE:
  ns-core [OPTIONS] < raw_f32le_mono_48k > enhanced_f32le_mono_48k

OPTIONS:
  --rate N                Input sample rate (must be 48000). Default 48000.
  --channels N            Must be 1. Default 1.
  --stats-fd N            Write JSON stats to fd N (default: stderr).
  --atten-lim-db F        DFN3 attenuation limit in dB. Default 100 (no limit).
  --post-filter           Enable DFN3 post-filter.
  --pf-beta F             Post-filter beta. Default 0.02.
  --target-rms-db F       Gain normaliser target. Default -23.
  --limiter-ceiling-db F  Peak ceiling. Default -3.
  --no-hpf                Disable the 60 Hz high-pass.
  --no-gain               Disable the gain normaliser.
  --no-limiter            Disable the limiter.
  --mix-strength F        VAD-gated mixing of the raw signal back in, 0..1.
                          0 = full suppression (stock DFN3). Default 0.
  --mix-smooth-ms F       Time constant for the mix factor. Default 30.
  --floor-db F            Never attenuate below this level. Default -45.
  --dry                   Bypass the model (plumbing test: HPF+gain+limiter only).
  --quiet                 No info lines on stderr.
";

struct Args {
    rate: usize,
    channels: usize,
    stats_fd: Option<i32>,
    atten_lim_db: f32,
    post_filter: bool,
    pf_beta: f32,
    target_rms_db: f32,
    limiter_ceiling_db: f32,
    hpf: bool,
    gain: bool,
    limiter: bool,
    dry: bool,
    quiet: bool,
    /// 0 = full suppression (stock DFN3 behaviour). Higher = mix more of the
    /// unprocessed signal back on frames where speech is present.
    mix_strength: f32,
    mix_smooth_ms: f32,
    /// Never attenuate the input below this level, so silence keeps a hint of
    /// room instead of sounding like a dead codec.
    floor_db: f32,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            rate: 48000,
            channels: 1,
            stats_fd: None,
            atten_lim_db: 100.0,
            post_filter: false,
            pf_beta: 0.02,
            target_rms_db: -23.0,
            limiter_ceiling_db: -3.0,
            hpf: true,
            gain: true,
            limiter: true,
            dry: false,
            quiet: false,
            mix_strength: 0.0,
            mix_smooth_ms: 30.0,
            floor_db: -45.0,
        }
    }
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--rate" => a.rate = next_num(&mut it, "--rate")?,
            "--channels" => a.channels = next_num(&mut it, "--channels")?,
            "--stats-fd" => a.stats_fd = Some(next_num(&mut it, "--stats-fd")?),
            "--atten-lim-db" => a.atten_lim_db = next_num(&mut it, "--atten-lim-db")?,
            "--post-filter" => a.post_filter = true,
            "--pf-beta" => a.pf_beta = next_num(&mut it, "--pf-beta")?,
            "--target-rms-db" => a.target_rms_db = next_num(&mut it, "--target-rms-db")?,
            "--limiter-ceiling-db" => {
                a.limiter_ceiling_db = next_num(&mut it, "--limiter-ceiling-db")?
            }
            "--no-hpf" => a.hpf = false,
            "--no-gain" => a.gain = false,
            "--no-limiter" => a.limiter = false,
            "--mix-strength" => a.mix_strength = next_num(&mut it, "--mix-strength")?,
            "--mix-smooth-ms" => a.mix_smooth_ms = next_num(&mut it, "--mix-smooth-ms")?,
            "--floor-db" => a.floor_db = next_num(&mut it, "--floor-db")?,
            "--dry" => a.dry = true,
            "--quiet" => a.quiet = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(a)
}

fn next_num<T: std::str::FromStr>(it: &mut impl Iterator<Item = String>, flag: &str) -> Result<T, String> {
    let raw = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
    raw.parse::<T>().map_err(|_| format!("{flag}: cannot parse '{raw}'"))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("ns-core: {e}");
        std::process::exit(1);
    }
}

/// Owns the output side: latency compensation (by *skipping* the model's leading
/// samples, never by delaying), a one-frame hold-back so the final partial frame
/// trims exactly, and length accounting.
struct Output {
    skip: usize,
    hold: Vec<u8>,
    written: u64,
    samples_out: u64,
    dropouts: u64,
}

impl Output {
    fn new(dfn_delay: usize) -> Self {
        Self {
            skip: dfn_delay,
            hold: Vec::new(),
            written: 0,
            samples_out: 0,
            dropouts: 0,
        }
    }

    fn write_out(&mut self, sig: &[f32], acc: &mut StatsAcc, w: &mut dyn Write) -> Result<(), String> {
        let mut out_bytes: Vec<u8> = Vec::with_capacity(sig.len() * 4);
        for y in sig.iter() {
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            out_bytes.extend_from_slice(&y.to_le_bytes());
            acc.out_peak = acc.out_peak.max(y.abs());
            acc.out_sq += (y * y) as f64;
            acc.out_n += 1;
        }
        let prev = std::mem::replace(&mut self.hold, out_bytes);
        self.flush(&prev, w)
    }

    fn flush(&mut self, bytes: &[u8], w: &mut dyn Write) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        w.write_all(bytes)
            .map_err(|e| format!("stdout write failed: {e}"))?;
        self.written += (bytes.len() / 4) as u64;
        Ok(())
    }

    fn finish(&mut self, samples_in: u64, w: &mut dyn Write) -> Result<(), String> {
        let mut bytes = std::mem::take(&mut self.hold);
        // DFN's lookahead means the last `skip` samples never emerge; pad so the
        // stream keeps the input's length (matters for aligned metrics).
        bytes.extend(std::iter::repeat_n(0u8, self.skip * 4));
        self.skip = 0;

        let need = samples_in.saturating_sub(self.written) as usize;
        let keep = need.min(bytes.len() / 4);
        if keep > 0 {
            let slice = bytes[..keep * 4].to_vec();
            self.flush(&slice, w)?;
        }
        let still = samples_in.saturating_sub(self.written);
        if still > 0 {
            let pad = vec![0u8; still as usize * 4];
            self.flush(&pad, w)?;
        }
        self.samples_out = self.written;
        Ok(())
    }
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    if args.rate != 48000 {
        return Err(format!(
            "input must be 48 kHz (DFN3's native rate); got {}. Resampling is not implemented yet.",
            args.rate
        ));
    }
    if args.channels != 1 {
        return Err(format!("only mono is implemented; got {} channels", args.channels));
    }

    let mut model: Option<DfTract> = if args.dry {
        None
    } else {
        // NOT RuntimeParams::default(): the library defaults are (-10, 30, 20)
        // with ReduceMask::MEAN, while upstream's CLI uses (-15, 35, 35) with Max.
        // These gate which decoder stages run per frame, and the difference is
        // large: with library defaults this pipeline measured 6.9 dB SI-SDR on
        // the DFN asset pair where upstream measures 20.0 dB.
        let mut rp = RuntimeParams::default()
            .with_thresholds(-15., 35., 35.)
            .with_mask_reduce(ReduceMask::MAX);
        rp = rp.with_atten_lim(args.atten_lim_db);
        if args.post_filter {
            rp = rp.with_post_filter(args.pf_beta);
        }
        Some(DfTract::new(DfParams::default(), &rp).map_err(|e| format!("model init failed: {e:?}"))?)
    };

    let hop = model.as_ref().map(|m| m.hop_size).unwrap_or(480);
    let dfn_delay = model
        .as_ref()
        .map(|m| (m.fft_size - m.hop_size) + m.lookahead * m.hop_size)
        .unwrap_or(0);
    let dt = hop as f32 / args.rate as f32;

    if !args.quiet {
        eprintln!(
            "ns-core: hop={hop} dfn_delay={dfn_delay} rate={} dry={} atten_lim_db={}",
            args.rate, args.dry, args.atten_lim_db
        );
    }

    let mut stats = StatsSink::new(args.stats_fd);
    let mut hpf = Biquad::highpass(args.rate as f32, 60.0, 0.707);
    let mut normalizer = GainNormalizer::new(args.target_rms_db);
    let mut limiter = if args.limiter {
        Some(LookaheadLimiter::new(args.limiter_ceiling_db, 100.0, hop, dt))
    } else {
        None
    };
    let mut out = Output::new(dfn_delay);

    let mut in_buf = Array2::<f32>::zeros((1, hop));
    let mut out_buf = Array2::<f32>::zeros((1, hop));

    let stdin = io::stdin();
    let mut reader = io::BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut writer = io::BufWriter::new(stdout.lock());

    let mut frame = vec![0f32; hop];
    let mut enh = vec![0f32; hop];
    let mut limited = vec![0f32; hop];
    let mut bytes = vec![0u8; hop * 4];

    let mut mix_state = 0.0f32;
    let mut acc = StatsAcc::default();
    let t0 = Instant::now();
    let mut samples_in: u64 = 0;

    loop {
        let mut filled = 0usize;
        while filled < bytes.len() {
            match reader.read(&mut bytes[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("stdin read failed: {e}")),
            }
        }
        if filled == 0 {
            break;
        }
        if filled % 4 != 0 {
            return Err("input ended mid-sample (not a multiple of 4 bytes)".into());
        }
        let n = filled / 4;
        for (i, f) in frame.iter_mut().enumerate().take(n) {
            *f = f32::from_le_bytes([
                bytes[i * 4],
                bytes[i * 4 + 1],
                bytes[i * 4 + 2],
                bytes[i * 4 + 3],
            ]);
        }
        if n < hop {
            for f in frame.iter_mut().skip(n) {
                *f = 0.0;
            }
        }
        samples_in += n as u64;

        // 1. High-pass: DC and handling rumble, before anything nonlinear.
        if args.hpf {
            for s in frame.iter_mut() {
                *s = hpf.process(*s);
            }
        }

        // 2. The model. Fail open per frame: raw audio beats silence mid-call.
        //    process() returns the per-frame local SNR in dB, which is the
        //    model's own speech-presence estimate — used as the mixer's gate.
        let mut lsnr = 35.0f32;
        match model.as_mut() {
            Some(m) => {
                for (dst, src) in in_buf.row_mut(0).iter_mut().zip(frame.iter()) {
                    *dst = *src;
                }
                match m.process(in_buf.view(), out_buf.view_mut()) {
                    Ok(l) => {
                        lsnr = l;
                        acc.model_ok += 1;
                        for (dst, src) in enh.iter_mut().zip(out_buf.row(0).iter()) {
                            *dst = *src;
                        }
                    }
                    Err(e) => {
                        out.dropouts += 1;
                        acc.dropouts += 1;
                        if acc.dropouts <= 5 {
                            eprintln!("ns-core: model error, failing open: {e:?}");
                        }
                        enh.copy_from_slice(&frame);
                    }
                }
            }
            None => enh.copy_from_slice(&frame),
        }

        // 2b. VAD-gated mixer: blend the unprocessed frame back in where speech
        //     is present, so onsets and sibilants are not over-suppressed.
        //     Gated by lsnr (low = noise only -> full suppression) and smoothed
        //     in time, because an unsmoothed per-frame factor IS the warble
        //     this block exists to prevent.
        if args.mix_strength > 0.0 || args.floor_db > -120.0 {
            let floor_amp = 10f32.powf(args.floor_db / 20.0);
            let gate = ((lsnr + 12.0) / 15.0).clamp(0.0, 1.0);
            let target = (args.mix_strength * gate).max(floor_amp);
            let tau = (args.mix_smooth_ms / 1000.0).max(1e-4);
            let coef = (1.0 - (-dt / tau).exp()).clamp(0.0, 1.0);
            mix_state += (target - mix_state) * coef;
            acc.mix_a = mix_state;
            acc.lsnr = lsnr;
            for (e, raw) in enh.iter_mut().zip(frame.iter()) {
                *e = (1.0 - mix_state) * *e + mix_state * *raw;
            }
        }

        // 3. Slow gain, applied per sample. After the model on purpose: DFN3
        //    normalises internally, so pre-gain duplicates its work, and a
        //    per-frame pre-gain steps at every hop boundary straight into the
        //    model's STFT.
        if args.gain {
            normalizer.apply_ramped(&mut enh, dt);
            acc.gain_db = normalizer.gain_db();
        }

        // 4. Limiter (one-frame lookahead) or direct pass.
        let ready = match limiter.as_mut() {
            Some(lim) => lim.push(&enh, &mut limited),
            None => {
                limited.copy_from_slice(&enh);
                true
            }
        };

        if ready {
            acc.limiter_gr_db = limiter.as_ref().map(|l| l.reduction_db()).unwrap_or(0.0);
            acc.in_peak = acc.in_peak.max(peak_dbfs(&limited));
            acc.in_sq += limited.iter().map(|x| (x * x) as f64).sum::<f64>();
            acc.in_n += limited.len() as u64;

            out.write_out(&limited, &mut acc, &mut writer)?;
            // Flush per frame. A live consumer (LADSPA plugin, attach layer)
            // needs each hop promptly; BufWriter otherwise emits in 8 KB bursts
            // of 2048 samples, which starved the downstream ring buffer and
            // caused constant underruns in the NoiseTorch plugin.
            writer.flush().map_err(|e| format!("stdout flush failed: {e}"))?;
            acc.frames += 1;

            if acc.frames as f32 * dt >= 1.0 {
                let elapsed = t0.elapsed().as_secs_f64();
                let audio = samples_in as f64 / args.rate as f64;
                let out_n = acc.out_n.max(1);
                let out_rms = (acc.out_sq / out_n as f64).sqrt() as f32;
                let in_rms = (acc.in_sq / acc.in_n.max(1) as f64).sqrt() as f32;
                stats.line(&format!(
                    "{{\"t\":{:.2},\"in_rms_db\":{:.1},\"out_rms_db\":{:.1},\"out_peak_db\":{:.1},\"gain_db\":{:.1},\"limiter_gr_db\":{:.1},\"mix_a\":{:.2},\"lsnr\":{:.1},\"frames\":{},\"dropouts\":{},\"rtf\":{:.4}}}",
                    audio,
                    20.0 * in_rms.max(1e-12).log10(),
                    20.0 * out_rms.max(1e-12).log10(),
                    20.0 * acc.out_peak.max(1e-12).log10(),
                    acc.gain_db,
                    acc.limiter_gr_db,
                    acc.mix_a,
                    acc.lsnr,
                    acc.frames,
                    acc.dropouts,
                    if audio > 0.0 { elapsed / audio } else { 0.0 },
                ));
                let keep = acc.dropouts;
                acc = StatsAcc::default();
                acc.dropouts = keep;
            }
        }
    }

    // Release the limiter's held frame, then finish with exact length trim.
    if let Some(lim) = limiter.as_mut() {
        lim.flush(&mut limited);
        out.write_out(&limited, &mut acc, &mut writer)?;
    }
    out.finish(samples_in, &mut writer)?;
    writer.flush().map_err(|e| format!("stdout flush failed: {e}"))?;

    let elapsed = t0.elapsed().as_secs_f64();
    let audio = samples_in.max(1) as f64 / args.rate as f64;
    if !args.quiet {
        eprintln!(
            "ns-core: done samples_in={} samples_out={} dropouts={} rtf={:.4}",
            samples_in,
            out.samples_out,
            out.dropouts,
            if audio > 0.0 { elapsed / audio } else { 0.0 }
        );
    }
    Ok(())
}

#[derive(Default)]
struct StatsAcc {
    in_sq: f64,
    in_n: u64,
    in_peak: f32,
    out_sq: f64,
    out_n: u64,
    out_peak: f32,
    gain_db: f32,
    limiter_gr_db: f32,
    frames: u64,
    model_ok: u64,
    dropouts: u64,
    mix_a: f32,
    lsnr: f32,
}

struct StatsSink {
    out: Box<dyn Write>,
}

impl StatsSink {
    fn new(fd: Option<i32>) -> Self {
        // `--stats-fd` adopts an inherited descriptor so the caller can read
        // stats without touching stderr. File descriptors are a Unix idea;
        // elsewhere stats go to stderr, which is what the Windows app reads.
        #[cfg(unix)]
        let out: Box<dyn Write> = match fd {
            Some(n) => {
                // SAFETY: the caller promised fd n is open for writing.
                let f = unsafe { File::from_raw_fd(n) };
                Box::new(f)
            }
            None => Box::new(io::stderr()),
        };
        #[cfg(not(unix))]
        let out: Box<dyn Write> = {
            if fd.is_some() {
                eprintln!("ns-core: --stats-fd is Unix-only; writing stats to stderr");
            }
            Box::new(io::stderr())
        };
        Self { out }
    }

    fn line(&mut self, s: &str) {
        let _ = writeln!(self.out, "{s}");
        let _ = self.out.flush();
    }
}
