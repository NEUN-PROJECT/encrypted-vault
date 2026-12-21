//! Sinkronisasi jaringan: relay bawaan + klien P2P untuk sinkronisasi lintas jaringan.
//!
//! Protokol: TCP, length-prefixed JSON. Semua data vault sudah terenkripsi;
//! relay tidak pernah melihat plaintext atau kunci.
//!
//! Alur:
//! 1. Klien menyambung ke relay, kirim Hello dengan device ID
//! 2. Relay beri daftar perangkat lain yang terhubung
//! 3. Perangkat saling push log (meta/<id>.nvl) dan pull blob (blobs/<id>.nvb)
//! 4. Data yang diterima ditulis ke folder vault lokal; logika sinkronisasi
//!    yang ada (reload_others / rebuild) otomatis mengambilnya.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, RwLock};

const RELAY_PORT: u16 = 42424;
const _DEFAULT_RELAY: &str = "relay.neun-vault.io:42424";
const FRAME_MAX: usize = 16 * 1024 * 1024;

/// Protokol pesan antar-perangkat melalui relay.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum NetMsg {
    Hello { device_id: String, device_name: String },
    Peers { devices: Vec<String> },
    LogPush { device_id: String, seq_from: u64, data: Vec<u8> },
    LogPull { from: String, device_id: String },
    BlobReq { from: String, to: String, blob_id: String },
    BlobData { from: String, to: String, blob_id: String, offset: u64, data: Vec<u8>, done: bool },
    Ack { device_id: String },
    Bye { device_id: String },
}

/// Informasi teman yang ditemukan.
#[derive(Clone, Debug)]
pub struct PeerInfo {
    pub device_id: String,
    pub device_name: String,
}

/// Konfigurasi sinkronisasi jaringan.
pub struct NetworkConfig {
    pub relay_addr: String,
    pub device_id: String,
    pub device_name: String,
    pub enabled: bool,
    pub vault_root: PathBuf,
}

/// State yang dibagi antara tugas jaringan dan UI.
pub struct NetworkState {
    pub config: NetworkConfig,
    pub peers: Arc<RwLock<Vec<PeerInfo>>>,
    pub connected: Arc<AtomicBool>,
    pub syncing: Arc<AtomicBool>,
    pub last_sync: Arc<std::sync::Mutex<Option<std::time::Instant>>>,
}

impl NetworkState {
    pub fn new(config: NetworkConfig) -> Self {
        Self {
            peers: Arc::new(RwLock::new(Vec::new())),
            connected: Arc::new(AtomicBool::new(false)),
            syncing: Arc::new(AtomicBool::new(false)),
            last_sync: Arc::new(std::sync::Mutex::new(None)),
            config,
        }
    }

    pub fn peer_count(&self) -> usize {
        self.peers.blocking_read().len()
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn is_syncing(&self) -> bool {
        self.syncing.load(Ordering::Relaxed)
    }
}

/// Perintah dari UI ke tugas jaringan.
enum NetCmd {
    Start,
    Stop,
    SyncNow,
    SetRelay(String),
}

/// Tungsi jaringan yang berjalan di latar belakang.
pub struct NetworkSync {
    cmd_tx: Option<mpsc::UnboundedSender<NetCmd>>,
    _thread: Option<std::thread::JoinHandle<()>>,
}

impl NetworkSync {
    pub fn new() -> Self {
        Self {
            cmd_tx: None,
            _thread: None,
        }
    }

    /// Mulai tugas jaringan di latar belakang (thread terpisah dengan tokio runtime).
    pub fn start(&mut self, state: Arc<NetworkState>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let state_clone = state.clone();

        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            let handle = rt.handle().clone();

            // Jalankan relay lokal sebagai cadangan bila tidak ada relay eksternal.
            handle.spawn(async move {
                if let Err(e) = run_local_relay(RELAY_PORT).await {
                    eprintln!("relay lokal error: {e}");
                }
            });

            // Loop perintah dari UI.
            rt.block_on(async move {
                let mut cmd_rx = cmd_rx;
                let mut client_task: Option<tokio::task::JoinHandle<()>> = None;

                loop {
                    tokio::select! {
                        Some(cmd) = cmd_rx.recv() => {
                            match cmd {
                                NetCmd::Start => {
                                    if client_task.is_none() {
                                        let s = state_clone.clone();
                                        client_task = Some(handle.spawn(async move {
                                            run_client(s).await;
                                        }));
                                    }
                                }
                                NetCmd::Stop => {
                                    if let Some(t) = client_task.take() {
                                        t.abort();
                                    }
                                }
                                NetCmd::SyncNow => {
                                    // Tugas klien sudah sync berkala.
                                }
                                NetCmd::SetRelay(_addr) => {
                                    if let Some(t) = client_task.take() {
                                        t.abort();
                                    }
                                    let s = state_clone.clone();
                                    client_task = Some(handle.spawn(async move {
                                        run_client(s).await;
                                    }));
                                }
                            }
                        }
                        else => break,
                    }
                }
            });
        });

        self.cmd_tx = Some(cmd_tx);
        self._thread = Some(thread);

        let _ = self.cmd_tx.as_ref().unwrap().send(NetCmd::Start);
    }

    pub fn stop(&mut self) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(NetCmd::Stop);
        }
    }

    pub fn sync_now(&self) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(NetCmd::SyncNow);
        }
    }

    pub fn set_relay(&self, addr: String) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(NetCmd::SetRelay(addr));
        }
    }

    pub fn is_running(&self) -> bool {
        self.cmd_tx.is_some()
    }
}

impl Default for NetworkSync {
    fn default() -> Self {
        Self::new()
    }
}

// ================================================================ relay lokal

/// Jalankan relay TCP sederhana di port lokal. Meneruskan pesan antar-klien.
async fn run_local_relay(port: u16) -> io::Result<()> {
    let listener = TcpListener::bind(format!("0.0.0.0:{port}")).await?;
    let clients: Arc<RwLock<HashMap<String, mpsc::UnboundedSender<Vec<u8>>>>> =
        Arc::new(RwLock::new(HashMap::new()));

    loop {
        let (stream, addr) = listener.accept().await?;
        let clients = clients.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_relay_client(stream, addr, clients).await {
                eprintln!("relay client {addr} error: {e}");
            }
        });
    }
}

async fn handle_relay_client(
    mut stream: TcpStream,
    _addr: std::net::SocketAddr,
    clients: Arc<RwLock<HashMap<String, mpsc::UnboundedSender<Vec<u8>>>>>,
) -> io::Result<()> {
    let mut device_id: Option<String> = None;
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();

    // Bagi stream agar bisa baca dan tulis dalam satu tugas lewat select!.
    let (mut read_half, mut write_half) = stream.split();

    loop {
        tokio::select! {
            // Baca pesan masuk.
            len_result = read_exact(&mut read_half, 4) => {
                let len = match len_result {
                    Ok(b) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize,
                    Err(_) => break,
                };
                if len == 0 || len > FRAME_MAX {
                    break;
                }
                let payload = match read_exact(&mut read_half, len).await {
                    Ok(p) => p,
                    Err(_) => break,
                };
                let msg: NetMsg = match serde_json::from_slice(&payload) {
                    Ok(m) => m,
                    Err(_) => break,
                };

                match msg {
                    NetMsg::Hello { device_id: did, device_name: _ } => {
                        device_id = Some(did.clone());
                        {
                            let mut c = clients.write().await;
                            c.insert(device_id.as_ref().unwrap().clone(), tx.clone());
                        }
                        // Beri daftar teman kepada si pengirim.
                        let peers: Vec<String> = {
                            let c = clients.read().await;
                            c.keys().cloned().filter(|k| k != device_id.as_ref().unwrap()).collect()
                        };
                        let reply = NetMsg::Peers { devices: peers };
                        let payload = serde_json::to_vec(&reply).unwrap();
                        let _ = tx.send(payload);
                    }
                    NetMsg::LogPush { device_id: ref _did, .. } => {
                        forward_to_others(&clients, device_id.as_deref(), &msg).await;
                    }
                    NetMsg::LogPull { from: _, device_id: ref target } => {
                        forward_to(&clients, target, &msg).await;
                    }
            NetMsg::BlobReq { from: _, ref to, .. } => {
                forward_to(&clients, to, &msg).await;
            }
            NetMsg::BlobData { from: _, ref to, .. } => {
                        forward_to(&clients, to, &msg).await;
                    }
                    NetMsg::Ack { device_id: ref did } => {
                        forward_to(&clients, did, &msg).await;
                    }
                    NetMsg::Bye { device_id: did } => {
                        if let Some(d) = device_id.as_ref() {
                            if d == &did {
                                clients.write().await.remove(d);
                            }
                        }
                        break;
                    }
                    _ => {}
                }
            }
            // Kirim pesan keluar dari channel.
            Some(out_msg) = rx.recv() => {
                let len = (out_msg.len() as u32).to_be_bytes();
                let mut framed = Vec::with_capacity(4 + out_msg.len());
                framed.extend_from_slice(&len);
                framed.extend_from_slice(&out_msg);
                if let Err(_) = write_half.write_all(&framed).await {
                    break;
                }
                if let Err(_) = write_half.flush().await {
                    break;
                }
            }
            else => break,
        }
    }

    if let Some(d) = device_id {
        clients.write().await.remove(&d);
    }
    Ok(())
}

/// Teruskan pesan ke semua klien kecuali pengirim.
async fn forward_to_others(
    clients: &Arc<RwLock<HashMap<String, mpsc::UnboundedSender<Vec<u8>>>>>,
    sender: Option<&str>,
    msg: &NetMsg,
) {
    let payload = serde_json::to_vec(msg).unwrap();
    let c = clients.read().await;
    for (id, tx) in c.iter() {
        if sender.map_or(true, |s| s != id) {
            let _ = tx.send(payload.clone());
        }
    }
}

/// Teruskan pesan ke satu klien.
async fn forward_to(
    clients: &Arc<RwLock<HashMap<String, mpsc::UnboundedSender<Vec<u8>>>>>,
    target: &str,
    msg: &NetMsg,
) {
    let payload = serde_json::to_vec(msg).unwrap();
    let c = clients.read().await;
    if let Some(tx) = c.get(target) {
        let _ = tx.send(payload);
    }
}

/// Baca tepat `n` byte dari stream.
async fn read_exact<S: tokio::io::AsyncRead + Unpin + ?Sized>(
    stream: &mut S,
    n: usize,
) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

// ================================================================ klien

/// Jalankan klien jaringan: sambung ke relay, tukar log dan blob.
async fn run_client(state: Arc<NetworkState>) {
    loop {
        if !state.config.enabled {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }

        state.connected.store(false, Ordering::Relaxed);

        let addr = state.config.relay_addr.clone();
        let device_id = state.config.device_id.clone();
        let device_name = state.config.device_name.clone();

        match TcpStream::connect(&addr).await {
            Ok(mut stream) => {
                state.connected.store(true, Ordering::Relaxed);
                eprintln!("terhubung ke relay {addr}");

                // Kirim Hello.
                let hello = NetMsg::Hello { device_id: device_id.clone(), device_name };
                let payload = serde_json::to_vec(&hello).unwrap();
                send_framed(&mut stream, &payload).await.ok();

                // Loop baca/tulis.
                if let Err(e) = client_loop(&mut stream, &state).await {
                    eprintln!("klien relay {addr} selesai: {e}");
                }
            }
            Err(e) => {
                eprintln!("tidak dapat menyambung ke relay {addr}: {e}");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }

        state.connected.store(false, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn send_framed(stream: &mut TcpStream, payload: &[u8]) -> io::Result<()> {
    let len = (payload.len() as u32).to_be_bytes();
    stream.write_all(&len).await?;
    stream.write_all(payload).await?;
    stream.flush().await
}

async fn client_loop(
    stream: &mut TcpStream,
    state: &Arc<NetworkState>,
) -> io::Result<()> {
    let vault_root = state.config.vault_root.clone();

    loop {
        // Baca panjang frame.
        let len_bytes = read_exact(stream, 4).await?;
        let len = u32::from_be_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]]) as usize;
        if len == 0 || len > FRAME_MAX {
            break;
        }
        let payload = read_exact(stream, len).await?;
        let msg: NetMsg = match serde_json::from_slice(&payload) {
            Ok(m) => m,
            Err(_) => break,
        };

        match msg {
            NetMsg::Peers { devices } => {
                let mut peers = state.peers.write().await;
                peers.clear();
                for d in devices {
                    peers.push(PeerInfo { device_id: d.clone(), device_name: d.clone() });
                }
                drop(peers);

                // Mulai sinkronisasi setelah daftar teman diterima.
                state.syncing.store(true, Ordering::Relaxed);
                let _ = do_sync(stream, &state, &vault_root).await;
                state.syncing.store(false, Ordering::Relaxed);
                *state.last_sync.lock().unwrap() = Some(std::time::Instant::now());
            }
            NetMsg::LogPush { device_id: did, data, .. } => {
                // Simpan log perangkat lain ke folder vault lokal.
                let rel = format!("meta/{did}.nvl");
                let _ = write_local(&vault_root, &rel, &data);
            }
            NetMsg::BlobData { blob_id, offset, data, done, .. } => {
                // Simpan chunk blob ke folder vault lokal.
                let rel = format!("blobs/{blob_id}.nvb");
                if offset == 0 {
                    let _ = std::fs::remove_file(vault_root.join(&rel));
                }
                let _ = append_local(&vault_root, &rel, &data);
                let _ = done;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Tulis data ke file lokal di bawah vault_root (ganti seluruh isi).
fn write_local(vault_root: &Path, rel: &str, data: &[u8]) -> io::Result<()> {
    let path = vault_root.join(rel);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, data)
}

/// Tambah data ke file lokal di bawah vault_root.
fn append_local(vault_root: &Path, rel: &str, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let path = vault_root.join(rel);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(data)
}

/// Lakukan sinkronisasi: push log sendiri, pull log teman.
async fn do_sync(stream: &mut TcpStream, state: &Arc<NetworkState>, vault_root: &Path) -> io::Result<()> {
    let device_id = &state.config.device_id;

    // Baca log sendiri dari vault dan kirim ke relay.
    let own_log_rel = format!("meta/{device_id}.nvl");
    let own_log_path = vault_root.join(&own_log_rel);
    if let Ok(data) = std::fs::read(&own_log_path) {
        if !data.is_empty() {
            let push = NetMsg::LogPush {
                device_id: device_id.clone(),
                seq_from: 0,
                data,
            };
            let payload = serde_json::to_vec(&push).unwrap();
            send_framed(stream, &payload).await.ok();
        }
    }

    // Pull log dari setiap teman.
    let peers = state.peers.read().await;
    for peer in peers.iter() {
        let pull = NetMsg::LogPull {
            from: device_id.clone(),
            device_id: peer.device_id.clone(),
        };
        let payload = serde_json::to_vec(&pull).unwrap();
        send_framed(stream, &payload).await.ok();
        // Tunggu sedikit antara permintaan.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(peers);

    Ok(())
}

/// Mulai sinkronisasi jaringan dari sisi vault (dipanggil saat refresh).
pub fn sync_vault(state: &Arc<NetworkState>) -> io::Result<()> {
    // Sinkronisasi dilakukan oleh client_loop secara otomatis saat ada koneksi.
    // Fungsi ini dipanggil untuk memicu sinkronisasi paksa jika diperlukan.
    let _ = state;
    Ok(())
}
