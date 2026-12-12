use crate::aaudio_out::AAudioOutput;
use crate::audio::TvAudioInput;
use log::{error, info, warn};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use myekraken_core::{RealtimeAudioHub, RealtimeSampleSink};
use openairplay2::{AudioSink, Event, Identity, Receiver};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DEFAULT_AIRPLAY_NAME: &str = "MyeKraken TV";
const DEFAULT_AIRPLAY_PORT: u16 = 7070;
const OVERRIDE_CONFIG_PATH: &str = "/data/local/tmp/myekraken_airplay.conf";

#[derive(Clone, Debug)]
pub struct AirPlayLocalConfig {
    pub name: String,
    pub port: u16,
    /// Optional password read strictly from a local device file (never committed to Git, never logged).
    pub password: Option<String>,
}

impl Default for AirPlayLocalConfig {
    fn default() -> Self {
        Self {
            name: DEFAULT_AIRPLAY_NAME.to_string(),
            port: DEFAULT_AIRPLAY_PORT,
            password: None,
        }
    }
}

impl AirPlayLocalConfig {
    /// Loads optional user settings (`name=...`, `port=...`, `password=...`) from local device
    /// storage only (`<data_dir>/airplay.conf` or `/data/local/tmp/myekraken_airplay.conf`).
    pub fn load(data_dir: &Path) -> Self {
        let mut cfg = Self::default();
        let candidates = [
            data_dir.join("airplay.conf"),
            PathBuf::from(OVERRIDE_CONFIG_PATH),
        ];
        for path in candidates {
            if let Ok(contents) = std::fs::read_to_string(&path) {
                info!("Loaded local AirPlay config from {}", path.display());
                for raw_line in contents.lines() {
                    let line = raw_line.trim();
                    if line.is_empty() || line.starts_with('#') {
                        continue;
                    }
                    if let Some((k, v)) = line.split_once('=') {
                        let key = k.trim();
                        let val = v.trim();
                        match key {
                            "name" if !val.is_empty() => cfg.name = val.to_string(),
                            "port" => {
                                if let Ok(p) = val.parse::<u16>() {
                                    if p >= 1024 {
                                        cfg.port = p;
                                    }
                                }
                            }
                            "password" if !val.is_empty() => cfg.password = Some(val.to_string()),
                            _ => {}
                        }
                    }
                }
            }
        }
        cfg
    }
}

#[derive(Clone, Debug, Default)]
pub struct AirPlaySnapshot {
    pub ready: bool,
    pub streaming: bool,
    pub paused: bool,
    pub advertised_name: String,
    pub port: u16,
    pub has_password: bool,
    pub peer: Option<String>,
    pub now_playing: Option<String>,
}

pub struct AirPlayReceiverInput {
    snapshot: Arc<Mutex<AirPlaySnapshot>>,
    streaming_flag: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    app_paused: Arc<AtomicBool>,
    shutdown_tx: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    worker: Option<JoinHandle<()>>,
}

impl AirPlayReceiverInput {
    pub fn start(hub: Arc<RealtimeAudioHub>, data_dir: PathBuf) -> Self {
        let cfg = AirPlayLocalConfig::load(&data_dir);
        let initial_snap = AirPlaySnapshot {
            ready: false,
            streaming: false,
            paused: false,
            advertised_name: cfg.name.clone(),
            port: cfg.port,
            has_password: cfg.password.is_some(),
            peer: None,
            now_playing: None,
        };
        let snapshot = Arc::new(Mutex::new(initial_snap));
        let streaming_flag = Arc::new(AtomicBool::new(false));
        let muted = Arc::new(AtomicBool::new(false));
        let app_paused = Arc::new(AtomicBool::new(false));
        let volume_gain_bits = Arc::new(AtomicU32::new(0.85_f32.to_bits()));
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();

        let snap_bg = Arc::clone(&snapshot);
        let stream_bg = Arc::clone(&streaming_flag);
        let muted_bg = Arc::clone(&muted);
        let paused_bg = Arc::clone(&app_paused);
        let vol_bg = Arc::clone(&volume_gain_bits);

        let worker = thread::Builder::new()
            .name("myekraken-airplay2".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        error!("Failed to build tokio runtime for AirPlay 2: {err}");
                        return;
                    }
                };
                rt.block_on(run_airplay_server(
                    cfg,
                    data_dir,
                    hub,
                    snap_bg,
                    stream_bg,
                    muted_bg,
                    paused_bg,
                    vol_bg,
                    shutdown_rx,
                ));
            })
            .ok();

        Self {
            snapshot,
            streaming_flag,
            muted,
            app_paused,
            shutdown_tx: Mutex::new(Some(shutdown_tx)),
            worker,
        }
    }

    pub fn snapshot(&self) -> AirPlaySnapshot {
        self.snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl TvAudioInput for AirPlayReceiverInput {
    fn source_label(&self) -> String {
        let snap = self.snapshot();
        if snap.streaming {
            if let Some(np) = snap.now_playing {
                return format!("AirPlay: {np}");
            }
            if let Some(peer) = snap.peer {
                return format!("AirPlay 2 ({peer})");
            }
            return "AirPlay 2 Streaming".to_string();
        }
        let lock_tag = if snap.has_password { " [PW]" } else { "" };
        if snap.ready {
            format!("AirPlay Ready: {}{}", snap.advertised_name, lock_tag)
        } else {
            format!("AirPlay :{} (Starting){}", snap.port, lock_tag)
        }
    }

    fn is_streaming(&self) -> bool {
        self.streaming_flag.load(Ordering::Acquire)
    }

    fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }

    fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
    }

    fn set_paused(&self, paused: bool) {
        self.app_paused.store(paused, Ordering::Release);
    }

    fn stop(&mut self) {
        if let Ok(mut tx) = self.shutdown_tx.lock() {
            if let Some(ch) = tx.take() {
                let _ = ch.send(());
            }
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AirPlayReceiverInput {
    fn drop(&mut self) {
        self.stop();
    }
}

fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    // Non-sending UDP connect lets the OS routing table pick the active LAN interface IP.
    for target in ["192.168.1.1:80", "10.0.0.1:80", "8.8.8.8:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(local) = sock.local_addr() {
                    if let IpAddr::V4(ip) = local.ip() {
                        if !ip.is_loopback() && !ip.is_unspecified() {
                            return Some(ip);
                        }
                    }
                }
            }
        }
    }
    None
}

fn airplay_db_to_gain(db: f32) -> f32 {
    if !db.is_finite() || db <= -140.0 {
        0.0
    } else if db >= 0.0 {
        1.0
    } else {
        10.0_f32.powf(db / 20.0).clamp(0.0, 1.0)
    }
}

fn format_peer(ip: IpAddr) -> String {
    match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(|v4| v4.to_string())
            .unwrap_or_else(|| v6.to_string()),
        IpAddr::V4(v4) => v4.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_airplay_server(
    cfg: AirPlayLocalConfig,
    data_dir: PathBuf,
    hub: Arc<RealtimeAudioHub>,
    snapshot: Arc<Mutex<AirPlaySnapshot>>,
    streaming_flag: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    app_paused: Arc<AtomicBool>,
    volume_gain_bits: Arc<AtomicU32>,
    shutdown_rx: tokio::sync::oneshot::Receiver<()>,
) {
    let identity_path = data_dir.join("airplay-identity");
    let identity = match Identity::load_or_create(&identity_path) {
        Ok(id) => {
            info!(
                "Loaded/created local AirPlay 2 Ed25519 identity at {} (pi={})",
                identity_path.display(),
                id.pi()
            );
            id
        }
        Err(err) => {
            warn!(
                "Could not persist AirPlay identity at {}: {err}; using ephemeral local identity",
                identity_path.display()
            );
            Identity::generate()
        }
    };

    // Derive a unique locally-administered unicast MAC from the local Ed25519 public key so
    // `deviceid` is stable across restarts and never collides with Sony's built-in AirPlay.
    let pk = identity.public_key();
    let derived_mac = [(pk[0] & 0xFE) | 0x02, pk[1], pk[2], pk[3], pk[4], pk[5]];

    let mut builder = Receiver::builder()
        .name(cfg.name.clone())
        .port(cfg.port)
        .mac(derived_mac)
        .identity(identity)
        .advertise(false); // We own mDNS via pure-Rust `mdns-sd` (no Avahi on Android).
    if let Some(pw) = cfg.password.clone() {
        builder = builder.password(pw);
    }

    let receiver = match builder.build() {
        Ok(r) => r,
        Err(err) => {
            error!("Failed to build AirPlay 2 receiver: {err}");
            return;
        }
    };

    let txt_strings = receiver.txt_records();
    let mut txt_map: HashMap<String, String> = HashMap::new();
    for entry in &txt_strings {
        if let Some((k, v)) = entry.split_once('=') {
            txt_map.insert(k.to_string(), v.to_string());
        }
    }

    // Start pure-Rust mDNS responder advertising `_airplay._tcp.local.` on `cfg.port`.
    let mdns_guard = start_mdns_advertisement(&cfg.name, cfg.port, &txt_map);
    if mdns_guard.is_some() {
        if let Ok(mut s) = snapshot.lock() {
            s.ready = true;
        }
    }

    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let ev_snap = Arc::clone(&snapshot);
    let ev_stream = Arc::clone(&streaming_flag);
    let ev_vol = Arc::clone(&volume_gain_bits);
    let ev_hub = Arc::clone(&hub);

    let event_task = tokio::spawn(async move {
        while let Some(ev) = ev_rx.recv().await {
            match ev {
                Event::SessionStarted {
                    rate,
                    channels,
                    peer,
                } => {
                    let peer_str = format_peer(peer);
                    info!(
                        "AirPlay 2 session started: peer={peer_str}, {rate}Hz, {channels}ch"
                    );
                    ev_hub.reset_all();
                    ev_stream.store(true, Ordering::Release);
                    if let Ok(mut s) = ev_snap.lock() {
                        s.streaming = true;
                        s.paused = false;
                        s.peer = Some(peer_str);
                    }
                }
                Event::Volume { db } => {
                    let gain = airplay_db_to_gain(db);
                    ev_vol.store(gain.to_bits(), Ordering::Release);
                    info!("AirPlay 2 volume: {db:.1} dB -> gain={gain:.3}");
                }
                Event::Metadata {
                    title,
                    artist,
                    album: _,
                } => {
                    let display = match (artist.as_deref(), title.as_deref()) {
                        (Some(a), Some(t)) if !a.is_empty() && !t.is_empty() => {
                            Some(format!("{a} - {t}"))
                        }
                        (_, Some(t)) if !t.is_empty() => Some(t.to_string()),
                        (Some(a), _) if !a.is_empty() => Some(a.to_string()),
                        _ => None,
                    };
                    if let Some(ref np) = display {
                        info!("AirPlay 2 Now Playing: {np}");
                    }
                    if let Ok(mut s) = ev_snap.lock() {
                        s.now_playing = display;
                    }
                }
                Event::Paused(p) => {
                    info!("AirPlay 2 paused={p}");
                    if let Ok(mut s) = ev_snap.lock() {
                        s.paused = p;
                    }
                }
                Event::Flushed => {
                    ev_hub.reset_all();
                }
                Event::SessionEnded => {
                    info!("AirPlay 2 session ended");
                    ev_stream.store(false, Ordering::Release);
                    ev_hub.reset_all();
                    if let Ok(mut s) = ev_snap.lock() {
                        s.streaming = false;
                        s.paused = false;
                        s.peer = None;
                        s.now_playing = None;
                    }
                }
                _ => {}
            }
        }
    });

    info!(
        "AirPlay 2 receiver listening on port {} as '{}' (password_required={})",
        cfg.port,
        cfg.name,
        cfg.password.is_some()
    );

    let sink_hub = Arc::clone(&hub);
    let sink_muted = Arc::clone(&muted);
    let sink_paused = Arc::clone(&app_paused);
    let sink_vol = Arc::clone(&volume_gain_bits);

    let server_fut = receiver.run(
        move |rate, channels| {
            Box::new(TvAirPlaySink::new(
                rate,
                channels,
                Arc::clone(&sink_hub),
                Arc::clone(&sink_muted),
                Arc::clone(&sink_paused),
                Arc::clone(&sink_vol),
            ))
        },
        ev_tx,
    );

    tokio::select! {
        res = server_fut => {
            if let Err(err) = res {
                error!("AirPlay 2 server exited with error: {err}");
            }
        }
        _ = shutdown_rx => {
            info!("AirPlay 2 receiver shutting down cleanly");
        }
    }

    streaming_flag.store(false, Ordering::Release);
    event_task.abort();
    if let Some((daemon, fullname)) = mdns_guard {
        let _ = daemon.unregister(&fullname);
        let _ = daemon.shutdown();
        info!("Unregistered mDNS service {fullname}");
    }
}

fn start_mdns_advertisement(
    instance_name: &str,
    port: u16,
    txt_map: &HashMap<String, String>,
) -> Option<(ServiceDaemon, String)> {
    let daemon = match ServiceDaemon::new() {
        Ok(d) => d,
        Err(err) => {
            error!("Failed to create mDNS daemon: {err}");
            return None;
        }
    };

    let lan_ip = detect_lan_ipv4();
    let host_name = "myekraken-tv.local.";
    let service_info = match lan_ip {
        Some(ip) => {
            info!("Advertising _airplay._tcp.local. '{instance_name}' at {ip}:{port}");
            ServiceInfo::new(
                "_airplay._tcp.local.",
                instance_name,
                host_name,
                IpAddr::V4(ip),
                port,
                txt_map.clone(),
            )
        }
        None => {
            warn!("Could not detect LAN IPv4 directly; using mdns-sd auto-addr");
            ServiceInfo::new(
                "_airplay._tcp.local.",
                instance_name,
                host_name,
                "",
                port,
                txt_map.clone(),
            )
            .map(|s| s.enable_addr_auto())
        }
    };

    let service_info = match service_info {
        Ok(info) => info,
        Err(err) => {
            error!("Failed to construct mDNS ServiceInfo: {err}");
            let _ = daemon.shutdown();
            return None;
        }
    };
    let fullname = service_info.get_fullname().to_string();
    if let Err(err) = daemon.register(service_info) {
        error!("Failed to register mDNS service '{fullname}': {err}");
        let _ = daemon.shutdown();
        return None;
    }
    info!("Registered mDNS service: {fullname}");
    Some((daemon, fullname))
}

struct TvAirPlaySink {
    sample_rate: u32,
    channels: usize,
    hub: Arc<RealtimeAudioHub>,
    muted: Arc<AtomicBool>,
    app_paused: Arc<AtomicBool>,
    volume_gain_bits: Arc<AtomicU32>,
    aaudio: Option<AAudioOutput>,
    start_instant: Instant,
    left: Vec<f32>,
    right: Vec<f32>,
    interleaved_out: Vec<f32>,
}

impl TvAirPlaySink {
    fn new(
        sample_rate: u32,
        channels: u8,
        hub: Arc<RealtimeAudioHub>,
        muted: Arc<AtomicBool>,
        app_paused: Arc<AtomicBool>,
        volume_gain_bits: Arc<AtomicU32>,
    ) -> Self {
        let rate = sample_rate.max(8_000);
        let aaudio = AAudioOutput::open_stereo_f32(rate as i32);
        Self {
            sample_rate: rate,
            channels: channels.max(1) as usize,
            hub,
            muted,
            app_paused,
            volume_gain_bits,
            aaudio,
            start_instant: Instant::now(),
            left: Vec::with_capacity(2048),
            right: Vec::with_capacity(2048),
            interleaved_out: Vec::with_capacity(4096),
        }
    }
}

impl AudioSink for TvAirPlaySink {
    fn write(&mut self, pcm: &[i16]) {
        let ch = self.channels;
        let frames = pcm.len() / ch;
        if frames == 0 {
            return;
        }

        self.left.clear();
        self.right.clear();
        const INV_I16: f32 = 1.0 / 32768.0;
        for f in 0..frames {
            let base = f * ch;
            let l = (pcm[base] as f32) * INV_I16;
            let r = if ch >= 2 {
                (pcm[base + 1] as f32) * INV_I16
            } else {
                l
            };
            self.left.push(l);
            self.right.push(r);
        }

        // Feed full-scale stereo audio into RealtimeAudioHub so visuals stay responsive even at low TV volume.
        let host_time = self.start_instant.elapsed().as_nanos() as u64;
        self.hub.write_stereo(
            &self.left,
            Some(&self.right),
            self.sample_rate as f64,
            host_time,
        );

        if self.app_paused.load(Ordering::Acquire) {
            self.aaudio = None;
            thread::sleep(Duration::from_secs_f64(
                frames as f64 / self.sample_rate as f64,
            ));
            return;
        }
        if self.aaudio.is_none() {
            self.aaudio = AAudioOutput::open_stereo_f32(self.sample_rate as i32);
        }

        let gain = if self.muted.load(Ordering::Acquire) {
            0.0
        } else {
            f32::from_bits(self.volume_gain_bits.load(Ordering::Acquire)).clamp(0.0, 1.0)
        };

        self.interleaved_out.clear();
        if gain == 0.0 {
            self.interleaved_out.resize(frames * 2, 0.0);
        } else {
            for (&sl, &sr) in self.left.iter().zip(self.right.iter()) {
                self.interleaved_out.push(sl * gain);
                self.interleaved_out.push(sr * gain);
            }
        }

        let mut paced = false;
        if let Some(out) = self.aaudio.as_mut() {
            match out.write_interleaved_f32(&self.interleaved_out) {
                Ok(_) => paced = true,
                Err(code) => {
                    warn!("AirPlay AAudio write error {code}; reopening stream");
                    self.aaudio = None;
                }
            }
        }
        if !paced {
            thread::sleep(Duration::from_secs_f64(
                frames as f64 / self.sample_rate as f64,
            ));
        }
    }

    fn flush(&mut self) {
        self.aaudio = None;
        self.hub.reset_all();
    }
}
