//! Windows attach layer.
//!
//! Windows has no user-space virtual microphone, so Cicada rides a signed
//! third-party driver rather than shipping its own (PLAN.md D3/D4). The plan's
//! pick is [Scream](https://github.com/duncanthrax/scream): it appears to every
//! app as a recording device and accepts raw PCM on a UDP socket.
//!
//! ```text
//! default mic ──cpal──► queue ──► ns-core.exe (stdio, f32) ──► Scream UDP :4010
//! ```
//!
//! The wire format is Scream's, taken from `Scream/savedata.cpp` in its driver:
//! 5-byte header plus up to 1152 bytes of PCM per datagram.
//!
//! | byte | meaning |
//! | --- | --- |
//! | 0 | sampling-freq marker: `freq/48000`, or `128 + freq/44100` when freq % 44100 == 0 |
//! | 1 | bits per sample |
//! | 2 | channel count |
//! | 3–4 | channel mask, little-endian (`3` = front left + front right) |
//!
//! Everything runs on one dedicated thread so the cpal stream is created and
//! dropped on the thread that owns it — WASAPI streams are not `Send`.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub use crate::model::{last_device, looks_like_device, save_last_device, trace, Device, Status};

const SAMPLE_RATE: u32 = 48_000;
const PAYLOAD_BYTES: usize = 1152;
const HEADER_BYTES: usize = 5;
const FRAMES_PER_PACKET: usize = PAYLOAD_BYTES / 4; // 16-bit stereo
const FRAME_HOP: usize = 480; // 10 ms, ns-core's hop
const MAX_QUEUE: usize = SAMPLE_RATE as usize; // 1 s of slack

struct Counters {
    packets: AtomicU64,
    starved: AtomicU64,
    frames_in: AtomicU64,
}

impl Counters {
    fn new() -> Self {
        Self {
            packets: AtomicU64::new(0),
            starved: AtomicU64::new(0),
            frames_in: AtomicU64::new(0),
        }
    }
}

struct Handle {
    device: String,
    stop: Arc<AtomicBool>,
    counters: Arc<Counters>,
    child: Option<Child>,
    join: Option<JoinHandle<()>>,
}

static PIPELINE: OnceLock<Mutex<Option<Handle>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Handle>> {
    PIPELINE.get_or_init(|| Mutex::new(None))
}

pub fn ns_core_path() -> String {
    if let Ok(p) = std::env::var("CICADA_NS_CORE") {
        if !p.is_empty() {
            return p;
        }
    }
    // The installer puts ns-core.exe next to cicada.exe.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("ns-core.exe");
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    "ns-core.exe".to_string()
}

pub fn scream_port() -> u16 {
    std::env::var("CICADA_SCREAM_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4010)
}

fn engine_label() -> String {
    format!("Scream UDP :{}", scream_port())
}

pub fn list_devices() -> Result<Vec<Device>, String> {
    let host = cpal::default_host();
    let mut out = Vec::new();
    for (idx, dev) in host
        .input_devices()
        .map_err(|e| format!("could not enumerate inputs: {e}"))?
        .enumerate()
    {
        let name = dev.name().unwrap_or_else(|_| format!("Input {idx}"));
        out.push(Device {
            id: idx.to_string(),
            name,
            kind: "source".into(),
        });
    }
    Ok(out)
}

/// Windows has no system-default-source query through cpal, so the first input
/// is the best guess and the UI shows the list.
pub fn default_device() -> Option<String> {
    list_devices().ok()?.first().map(|d| d.id.clone())
}

pub fn status() -> Result<Status, String> {
    let ns = ns_core_path();
    let guard = slot().lock().map_err(|_| "pipeline lock poisoned")?;
    let base = Status {
        active: false,
        filtered_source: None,
        filtered_node_id: None,
        node_state: None,
        device: None,
        ns_core_pids: vec![],
        engine_path: engine_label(),
        ns_core_path: ns.clone(),
        engine_ok: true,
        ns_core_ok: std::path::Path::new(&ns).is_file(),
        last_error: None,
    };
    match guard.as_ref() {
        Some(h) => Ok(Status {
            active: true,
            filtered_source: Some("Scream (Virtual Audio Device)".into()),
            node_state: Some(if h.counters.packets.load(Ordering::Relaxed) > 0 {
                "running".into()
            } else {
                "starting".into()
            }),
            device: Some(h.device.clone()),
            ..base
        }),
        None => Ok(base),
    }
}

pub fn enable(device: &str) -> Result<Status, String> {
    disable()?;

    let ns = ns_core_path();
    if !std::path::Path::new(&ns).is_file() {
        return Err(format!(
            "ns-core.exe not found at {ns} — reinstall Cicada, or set CICADA_NS_CORE"
        ));
    }

    let idx: usize = device.parse().map_err(|_| "bad device id")?;
    let stop = Arc::new(AtomicBool::new(false));
    let counters = Arc::new(Counters::new());

    let (ready_tx, ready_rx) = mpsc::channel::<Result<(Child, String), String>>();

    let stop_t = stop.clone();
    let counters_t = counters.clone();
    let join = thread::spawn(move || {
        match start_stream(idx, &ns, stop_t.clone(), counters_t) {
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
            Ok((stream, child, name)) => {
                let _ = ready_tx.send(Ok((child, name)));
                // The stream and child live on this thread until stop is set.
                let _ = stream;
                while !stop_t.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
    });

    // Report a real startup error to the UI instead of a silent dead toggle.
    let (child, device_name) = match ready_rx.recv_timeout(Duration::from_secs(8)) {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) => {
            let _ = slot().lock().map(|mut g| g.take());
            return Err(e);
        }
        Err(_) => {
            stop.store(true, Ordering::Relaxed);
            let _ = slot().lock().map(|mut g| g.take());
            return Err("the microphone did not start within 8 s".into());
        }
    };

    {
        let mut guard = slot().lock().map_err(|_| "pipeline lock poisoned")?;
        *guard = Some(Handle {
            device: device_name.clone(),
            stop,
            counters,
            child: Some(child),
            join: Some(join),
        });
    }
    save_last_device(device);
    trace(&format!("windows pipeline up on {device_name}"));
    status()
}

/// Builds the child, the socket, the capture stream and the pump on one thread.
fn start_stream(
    idx: usize,
    ns_core: &str,
    stop: Arc<AtomicBool>,
    counters: Arc<Counters>,
) -> Result<(cpal::Stream, Child, String), String> {
    let mut child: Child = Command::new(ns_core)
        .arg("--quiet")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start ns-core.exe: {e}"))?;

    let child_in = child.stdin.take().ok_or("ns-core stdin unavailable")?;
    let mut child_out = child.stdout.take().ok_or("ns-core stdout unavailable")?;

    let socket = std::net::UdpSocket::bind("127.0.0.1:0")
        .map_err(|e| format!("could not open a UDP socket: {e}"))?;
    socket
        .connect(("127.0.0.1", scream_port()))
        .map_err(|e| {
            format!(
                "could not reach the Scream driver on 127.0.0.1:{} ({e}). Is the Scream virtual \
                 audio device installed?",
                scream_port()
            )
        })?;

    let host = cpal::default_host();
    let dev = host
        .input_devices()
        .map_err(|e| format!("could not enumerate inputs: {e}"))?
        .nth(idx)
        .ok_or("the selected microphone disappeared")?;
    let dev_name = dev.name().unwrap_or_else(|_| "microphone".into());

    let config = cpal::StreamConfig {
        channels: 1,
        sample_rate: cpal::SampleRate(SAMPLE_RATE),
        buffer_size: cpal::BufferSize::Default,
    };

    let queue: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_QUEUE)));
    let q = queue.clone();
    let c = counters.clone();
    let stream = dev
        .build_input_stream(
            &config,
            move |data: &[f32], _| {
                c.frames_in.fetch_add(data.len() as u64, Ordering::Relaxed);
                if let Ok(mut q) = q.try_lock() {
                    for &s in data {
                        if q.len() >= MAX_QUEUE {
                            q.pop_front();
                        }
                        q.push_back(s);
                    }
                }
            },
            move |err| eprintln!("[cicada] capture error: {err}"),
            None,
        )
        .map_err(|e| format!("could not open the microphone: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("could not start the microphone: {e}"))?;

    // Pump thread: mic -> ns-core -> Scream.
    let stop_p = stop.clone();
    let counters_p = counters.clone();
    thread::spawn(move || {
        let mut child_in = child_in;
        let mut mic_buf: Vec<f32> = Vec::with_capacity(FRAME_HOP * 4);
        let mut out_buf: Vec<f32> = Vec::with_capacity(FRAMES_PER_PACKET * 4);
        let mut raw = vec![0u8; 16 * 1024];
        let mut packet = Vec::with_capacity(HEADER_BYTES + PAYLOAD_BYTES);

        while !stop_p.load(Ordering::Relaxed) {
            if let Ok(mut q) = queue.lock() {
                mic_buf.extend(q.drain(..));
            }

            while mic_buf.len() >= FRAME_HOP {
                let mut bytes = Vec::with_capacity(FRAME_HOP * 4);
                for s in mic_buf.drain(..FRAME_HOP) {
                    bytes.extend_from_slice(&s.to_le_bytes());
                }
                if child_in.write_all(&bytes).is_err() {
                    stop_p.store(true, Ordering::Relaxed);
                    return;
                }
            }

            match child_out.read(&mut raw) {
                Ok(0) => {
                    stop_p.store(true, Ordering::Relaxed);
                    return;
                }
                Ok(n) => {
                    let mut i = 0;
                    while i + 4 <= n {
                        out_buf.push(f32::from_le_bytes([
                            raw[i],
                            raw[i + 1],
                            raw[i + 2],
                            raw[i + 3],
                        ]));
                        i += 4;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => {
                    stop_p.store(true, Ordering::Relaxed);
                    return;
                }
            }

            while out_buf.len() >= FRAMES_PER_PACKET {
                packet.clear();
                packet.push((SAMPLE_RATE / 48_000) as u8); // 1 for 48 kHz
                packet.push(16); // bits per sample
                packet.push(2); // duplicate mono to stereo
                packet.push(0x03); // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
                packet.push(0x00);
                for s in out_buf.drain(..FRAMES_PER_PACKET) {
                    let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                    let le = v.to_le_bytes();
                    packet.extend_from_slice(&[le[0], le[1], le[0], le[1]]);
                }
                if socket.send(&packet).is_ok() {
                    counters_p.packets.fetch_add(1, Ordering::Relaxed);
                } else {
                    counters_p.starved.fetch_add(1, Ordering::Relaxed);
                }
            }

            thread::sleep(Duration::from_millis(2));
        }
        drop(child_in); // EOF lets ns-core exit on its own
    });

    Ok((stream, child, dev_name))
}

pub fn disable() -> Result<Status, String> {
    let handle = {
        let mut guard = slot().lock().map_err(|_| "pipeline lock poisoned")?;
        guard.take()
    };
    if let Some(mut h) = handle {
        h.stop.store(true, Ordering::Relaxed);
        if let Some(j) = h.join.take() {
            let _ = j.join();
        }
        // The stream is dropped when the thread ends; then the child goes.
        if let Some(mut c) = h.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    status()
}

pub fn paths() -> (String, String) {
    (engine_label(), ns_core_path())
}
