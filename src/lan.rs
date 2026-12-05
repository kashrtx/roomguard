//! A single authoritative panel with certificate-pinned LAN keypads.
//! A temporary six-digit code authenticates SRP pairing before the host approves.
//! Discovery is a hint. Subsequent sessions pin the certificate learned during pairing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, Sender};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, ServerConfig, ServerConnection, SignatureScheme, StreamOwned};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use sha2::Sha256;
use srp::{client::SrpClient, groups::G_2048, server::SrpServer};

use crate::audio::{BellPattern, KeypadCue, Pattern};
use crate::engine::{EngineMsg, View};
use crate::engine::types::{Key, Led, Model, SirenModel, StatusKind, ZoneView};
use crate::util;

const DISCOVERY_PORT: u16 = 37854;
const PANEL_PORT: u16 = 37855;
const QUERY: &[u8] = b"RoomGuard discover 1";
const MAX_FRAME: usize = 24 * 1024;
const MAX_CONNECTIONS: usize = 20;
const MAX_DEVICES: usize = 12;
const IO_TIMEOUT: Duration = Duration::from_secs(6);
const INVITE_TIME: Duration = Duration::from_secs(180);
const INVITE_ATTEMPTS: u8 = 5;
pub const CAMERA_GRACE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Local,
    Host,
    Keypad,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mode: Mode,
    pub name: String,
    pub address: String,
    pub siren: bool,
    pub share_camera: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { mode: Mode::Local, name: String::new(), address: String::new(), siren: false, share_camera: false }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub revision: u64,
    pub epoch: u64,
    pub model: Model,
    pub status: StatusKind,
    pub title: String,
    pub detail: String,
    pub lcd: [String; 2],
    pub leds: [Led; 11],
    pub lcd_leds: [Led; 4],
    pub backlight: f32,
    pub contrast: f32,
    pub armed: bool,
    pub zones: Vec<ZoneView>,
    pub sounder: Pattern,
    pub bell: BellPattern,
    pub siren: SirenModel,
    pub buzzer: u8,
    pub cue: Option<(u64, crate::audio::ChimeKind)>,
    #[serde(default)]
    pub audio: Vec<(u64, KeypadCue)>,
    #[serde(default)]
    pub lcd_cursor: Option<(usize, usize)>,
    #[serde(default)]
    pub all_on: bool,
    #[serde(default = "full_voice")]
    pub voice_level: u8,
}

fn full_voice() -> u8 { 3 }

impl Snapshot {
    pub fn new(view: &View, epoch: u64, sounder: Pattern, bell: BellPattern, buzzer: u8, cue: Option<(u64, crate::audio::ChimeKind)>) -> Self {
        let (mut lcd, mut title, mut detail) = (view.lcd.clone(), view.status_title.clone(), view.status_detail.clone());
        // Service screens can show raw programming. They belong on the host only.
        if view.programming {
            lcd = ["PANEL IN SERVICE".into(), "USE HOST KEYPAD".into()];
            title = "Panel in service".into();
            detail.clear();
        }
        Self {
            revision: 0, epoch, model: view.model, status: view.status, title, detail, lcd,
            leds: view.leds, lcd_leds: view.lcd_leds, backlight: view.backlight, contrast: view.contrast,
            armed: view.armed, zones: view.zones.clone(), sounder, bell, siren: view.siren, buzzer, cue,
            audio: Vec::new(), lcd_cursor: (!view.programming).then_some(view.lcd_cursor).flatten(),
            all_on: view.all_on, voice_level: full_voice(),
        }
    }

    pub fn view(&self, fresh: bool, left: Option<Duration>) -> View {
        let detail = if !fresh {
            "Showing last known state".into()
        } else if let Some(left) = left {
            let seconds = left.as_millis().div_ceil(1000);
            format!("{seconds} s remaining")
        } else {
            self.detail.clone()
        };
        View {
            seq: self.revision, model: self.model, status: self.status, lcd: self.lcd.clone(), leds: self.leds,
            lcd_leds: self.lcd_leds, lcd_cursor: self.lcd_cursor, all_on: self.all_on,
            backlight: self.backlight, contrast: self.contrast, armed: self.armed,
            status_title: if fresh { self.title.clone() } else { "Host disconnected".into() }, status_detail: detail,
            zones: self.zones.clone(), bell: fresh && self.bell != BellPattern::Off, siren: self.siren,
            hint: if fresh { "Network keypad · Panel settings are on the host".into() } else { "Waiting for RoomGuard host".into() },
            ..View::default()
        }
    }
}

/// Wire key IDs shared with the Android keypad.
pub fn key_id(key: Key) -> u8 {
    match key {
        Key::Digit(d) => d, Key::Star => 10, Key::Hash => 11, Key::Fire => 12, Key::Aux => 13,
        Key::Panic => 14, Key::Left => 15, Key::Right => 16, Key::Stay => 17, Key::Away => 18,
        Key::Chime => 19, Key::Reset => 20, Key::Exit => 21,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraReport {
    pub ready: bool,
    pub motion: bool,
}
#[derive(Clone)]
pub struct CameraZone {
    pub model: Model,
    pub zone: u8,
    pub device: String,
    pub active: Option<bool>,
}
#[derive(Clone)]
pub struct Remote {
    pub panel: Arc<Snapshot>,
    pub deadline: Option<Instant>,
    pub received: Instant,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HostFound {
    pub name: String,
    pub fingerprint: String,
    #[serde(skip)]
    pub address: String,
}
#[derive(Clone)]
pub struct Pending {
    pub id: String,
    pub name: String,
    pub camera: bool,
    pub address: Ipv4Addr,
}
#[derive(Clone)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub camera: bool,
    pub zone: u8,
    pub model: Option<Model>,
    pub online: bool,
}
#[derive(Default)]
pub struct Display {
    pub message: String,
    pub invite: Option<(String, u64)>,
    pub pending: Vec<Pending>,
    pub devices: Vec<Device>,
    pub hosts: Vec<HostFound>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Credential {
    fingerprint: String,
    device: String,
    token: String,
}
#[derive(Serialize, Deserialize)]
struct Identity {
    cert: Vec<u8>,
    private_key: Vec<u8>,
    devices: Vec<Trusted>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Trusted {
    id: String,
    name: String,
    proof: String,
    camera: bool,
    zone: u8,
    #[serde(default)]
    model: Option<Model>,
}
struct Invite {
    code: String,
    salt: [u8; 16],
    verifier: Vec<u8>,
    remaining: u8,
    end: Instant,
}
enum Decision {
    Pending,
    Rejected,
    Approved(Credential),
}
struct Join {
    info: Pending,
    end: Instant,
    decision: Decision,
}
struct Seen {
    generation: u64,
    at: Instant,
    camera: Option<CameraReport>,
}

#[derive(Default)]
struct State {
    identity: Option<Identity>,
    fingerprint: String,
    message: String,
    invite: Option<Invite>,
    joins: HashMap<String, Join>,
    seen: HashMap<String, Seen>,
    snapshot: Option<Arc<Snapshot>>,
    deadline: Option<Instant>,
    camera: Option<CameraReport>,
    remote: Option<Remote>,
    hosts: Vec<HostFound>,
}

enum ClientCmd {
    Discover,
    Pair { address: String, code: String, name: String, camera: bool },
    Forget,
    Key { key: u8, epoch: u64, at: Instant },
}

#[derive(Clone)]
pub struct Handle {
    pub mode: Mode,
    state: Arc<Mutex<State>>,
    commands: SyncSender<ClientCmd>,
    stopped: Arc<AtomicBool>,
    context: eframe::egui::Context,
}

pub fn start(cfg: &Config, engine: Sender<EngineMsg>, context: eframe::egui::Context) -> Handle {
    let (commands, rx) = mpsc::sync_channel(32);
    let handle = Handle {
        mode: cfg.mode, state: Arc::new(Mutex::new(State::default())), commands,
        stopped: Arc::new(AtomicBool::new(false)), context,
    };
    let worker = handle.clone();
    let cfg = cfg.clone();
    if cfg.mode != Mode::Local {
        let _ = std::thread::Builder::new().name("roomguard-lan".into()).spawn(move || {
            let result = if cfg.mode == Mode::Host { host(&worker, &cfg, engine) } else { client(&worker, &cfg, rx); Ok(()) };
            if let Err(error) = result {
                worker.message(format!("Network unavailable · {error}"));
            }
        });
    }
    handle
}

impl Handle {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
    fn message(&self, message: String) {
        self.state().message = message;
        self.context.request_repaint();
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
    pub fn display(&self) -> Display {
        let s = self.state();
        let now = Instant::now();
        let invite = s.invite.as_ref().and_then(|i| {
            let seconds = i.end.checked_duration_since(now)?.as_secs();
            (i.remaining > 0).then(|| (i.code.clone(), seconds))
        });
        let mut pending: Vec<Pending> = s.joins.values()
            .filter(|j| now < j.end && matches!(j.decision, Decision::Pending))
            .map(|j| j.info.clone()).collect();
        pending.sort_by(|a, b| a.name.cmp(&b.name));
        let devices = s.identity.as_ref().map(|i| i.devices.iter().map(|d| Device {
            id: d.id.clone(), name: d.name.clone(), camera: d.camera, zone: d.zone, model: d.model,
            online: s.seen.get(&d.id).is_some_and(|seen| now.saturating_duration_since(seen.at) < IO_TIMEOUT),
        }).collect()).unwrap_or_default();
        Display { invite, message: s.message.clone(), pending, devices, hosts: s.hosts.clone() }
    }
    pub fn invite(&self) {
        if self.mode != Mode::Host { return; }
        let fingerprint = self.state().fingerprint.clone();
        if fingerprint.is_empty() { return; }
        let generated = (|| {
            // Rejection sampling keeps all six-digit codes equally likely, including leading zeroes.
            let upper = u32::MAX - u32::MAX % 1_000_000;
            let code = loop {
                let draw = u32::from_be_bytes(random_bytes()?);
                if draw < upper { break format!("{:06}", draw % 1_000_000); }
            };
            let salt = random_bytes()?;
            let verifier = SrpClient::<Sha256>::new(&G_2048)
                .compute_verifier(&pairing_identity(&fingerprint), code.as_bytes(), &salt);
            Ok::<_, io::Error>(Invite {
                code, salt, verifier, remaining: INVITE_ATTEMPTS, end: Instant::now() + INVITE_TIME,
            })
        })();
        match generated {
            Ok(invitation) => {
                let mut state = self.state();
                state.invite = Some(invitation);
                state.message = "Hosting on this network".into();
            }
            Err(error) => self.message(error.to_string()),
        }
        self.context.request_repaint();
    }
    pub fn approve(&self, id: &str, allow: bool) {
        if self.mode != Mode::Host { return; }
        let result = self.approve_inner(id, allow);
        if let Err(error) = result {
            self.message(error.to_string());
        }
        self.context.request_repaint();
    }
    fn approve_inner(&self, id: &str, allow: bool) -> io::Result<()> {
        let mut s = self.state();
        let Some(join) = s.joins.get_mut(id).filter(|j| Instant::now() < j.end && matches!(j.decision, Decision::Pending)) else {
            return Ok(());
        };
        if !allow {
            join.decision = Decision::Rejected;
            return Ok(());
        }
        let info = join.info.clone();
        let Some(identity) = s.identity.as_mut() else { return Ok(()); };
        if identity.devices.len() >= MAX_DEVICES {
            return Err(invalid("Remove a paired device before approving another."));
        }
        let device = secret(16)?;
        let token = secret(32)?;
        identity.devices.push(Trusted {
            id: device.clone(), name: info.name, proof: util::sha256_hex(token.as_bytes()), camera: info.camera, zone: 0, model: None,
        });
        if let Err(error) = save_identity(identity) {
            identity.devices.pop();
            return Err(error);
        }
        let credential = Credential { fingerprint: s.fingerprint.clone(), device, token };
        if let Some(join) = s.joins.get_mut(id) {
            join.decision = Decision::Approved(credential);
        }
        Ok(())
    }
    pub fn assign(&self, id: &str, model: Model, zone: u8) {
        if zone as usize > model.zone_count() { return; }
        let mut s = self.state();
        if let Some(i) = s.identity.as_mut() {
            if zone != 0 && i.devices.iter().any(|d| d.model == Some(model) && d.zone == zone && d.id != id) {
                return;
            }
            if let Some(index) = i.devices.iter().position(|d| d.id == id && d.camera) {
                let previous = i.devices[index].clone();
                i.devices[index].zone = zone;
                i.devices[index].model = (zone != 0).then_some(model);
                if let Err(error) = save_identity(i) {
                    i.devices[index] = previous;
                    s.message = format!("Couldn't save camera assignment · {error}");
                }
            }
        }
        self.context.request_repaint();
    }
    pub fn revoke(&self, id: &str) {
        let mut s = self.state();
        if let Some(i) = s.identity.as_mut() {
            if let Some(index) = i.devices.iter().position(|d| d.id == id) {
                let device = i.devices.remove(index);
                if let Err(error) = save_identity(i) {
                    i.devices.insert(index, device);
                    s.message = format!("Couldn't revoke the device · {error}");
                } else {
                    s.seen.remove(id);
                }
            }
        }
        self.context.request_repaint();
    }
    pub fn snapshot(&self, mut snapshot: Snapshot, deadline: Option<Instant>) {
        let mut s = self.state();
        if let Some(old) = &s.snapshot {
            snapshot.revision = old.revision;
            if *old.as_ref() != snapshot {
                snapshot.revision += 1;
                s.snapshot = Some(Arc::new(snapshot));
            }
        } else {
            snapshot.revision = 1;
            s.snapshot = Some(Arc::new(snapshot));
        }
        s.deadline = deadline;
    }
    pub fn authorized(&self, device: &str, generation: u64) -> bool {
        self.state().seen.get(device).is_some_and(|seen| seen.generation == generation)
    }
    pub fn camera_zones(&self, model: Model, now: Instant) -> Vec<CameraZone> {
        let s = self.state();
        s.identity.as_ref().map(|i| i.devices.iter().filter(|d| d.zone != 0 && d.camera && d.model == Some(model)).map(|d| {
            let active = s.seen.get(&d.id).filter(|seen| now.saturating_duration_since(seen.at) < CAMERA_GRACE)
                .and_then(|seen| seen.camera).filter(|c| c.ready).map(|c| c.motion);
            CameraZone { model, zone: d.zone, device: d.name.clone(), active }
        }).collect()).unwrap_or_default()
    }
    pub fn discover(&self) { let _ = self.commands.try_send(ClientCmd::Discover); }
    pub fn forget(&self) { let _ = self.commands.try_send(ClientCmd::Forget); }
    pub fn pair(&self, address: String, code: String, name: String, camera: bool) {
        let _ = self.commands.try_send(ClientCmd::Pair { address, code, name, camera });
    }
    pub fn key(&self, key: Key, now: Instant) -> bool {
        let Some(remote) = self.remote().filter(|r| now.saturating_duration_since(r.received) < Duration::from_millis(1300)) else { return false; };
        self.commands.try_send(ClientCmd::Key { key: key_id(key), epoch: remote.panel.epoch, at: now }).is_ok()
    }
    pub fn remote(&self) -> Option<Remote> { self.state().remote.clone() }
    pub fn camera(&self, value: Option<CameraReport>) { self.state().camera = value; }
}

fn invalid(message: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }
fn data(file: &str) -> PathBuf { util::data_dir().join(file) }

fn secret(bytes: usize) -> io::Result<String> {
    let mut raw = vec![0; bytes];
    getrandom::getrandom(&mut raw).map_err(|_| io::Error::other("Unable to generate a secure random link code"))?;
    Ok(util::hex_encode(&raw))
}

fn equal(a: &str, b: &str) -> bool { bool::from(a.as_bytes().ct_eq(b.as_bytes())) }
fn is_hex(text: &str, length: usize) -> bool { text.len() == length && text.bytes().all(|b| b.is_ascii_hexdigit()) }
fn pin(cert: &[u8]) -> String { util::sha256_hex(cert)[..32].to_owned() }

fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut result = [0; N];
    getrandom::getrandom(&mut result).map_err(|_| io::Error::other("Secure random values are unavailable"))?;
    Ok(result)
}

fn short_code(value: &str) -> Option<String> {
    let code: String = value.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    (code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())).then_some(code)
}

fn pairing_identity(fingerprint: &str) -> Vec<u8> {
    // Bind both proofs to the certificate on this TLS connection. A relay with
    // a different certificate cannot forward a valid proof to the real host.
    format!("RoomGuard pairing v2/{fingerprint}").into_bytes()
}

fn srp_public(field: &str) -> io::Result<Vec<u8>> {
    if field.is_empty() || field.len() > 512 || field.starts_with("00") {
        return Err(invalid("Invalid pairing parameters"));
    }
    util::hex_decode(field).ok_or_else(|| invalid("Invalid pairing parameters"))
}

fn name(str: &str) -> String {
    let name: String = str.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() { "RoomGuard keypad".into() } else { name }
}

fn save_identity(identity: &Identity) -> io::Result<()> {
    let bytes = serde_json::to_vec(identity).map_err(|_| invalid("Couldn't encode host identity"))?;
    util::write_atomic(&data("network-host.json"), &bytes)
}

fn load_identity() -> io::Result<Identity> {
    match std::fs::read(data("network-host.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| invalid("The saved host identity is damaged.")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let cert = rcgen::generate_simple_self_signed(vec!["roomguard.local".into()]).map_err(io::Error::other)?;
            let identity = Identity {
                cert: cert.cert.der().to_vec(), private_key: cert.key_pair.serialize_der(), devices: Vec::new(),
            };
            save_identity(&identity)?;
            Ok(identity)
        }
        Err(error) => Err(error),
    }
}

/// Picks the default-interface address without sending a packet.
pub fn host_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(("192.0.2.1", 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if local_ip(ip) => Some(ip),
        _ => None,
    }
}

fn local_ip(ip: Ipv4Addr) -> bool { ip.is_private() || ip.is_link_local() || ip.is_loopback() }

fn socket(address: SocketAddr) -> io::Result<TcpStream> {
    let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
    prepare(&tcp)?;
    Ok(tcp)
}

fn prepare(tcp: &TcpStream) -> io::Result<()> {
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(IO_TIMEOUT))?;
    tcp.set_write_timeout(Some(IO_TIMEOUT))
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Request {
    PairStart { public: String },
    PairProof { proof: String, name: String, camera: bool },
    Login { device: String, token: String },
    Wait,
    Poll { revision: u64, epoch: u64, keys: Vec<u8>, camera: Option<CameraReport> },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Reply<'a> {
    Error { message: &'static str },
    PairChallenge { public: &'a str, salt: &'a str },
    PairVerified { proof: &'a str },
    Pending,
    Joined { fingerprint: &'a str, device: &'a str, token: &'a str },
    State { panel: Option<&'a Snapshot>, remaining_ms: Option<u64> },
    Ready,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Incoming {
    Error { message: String },
    PairChallenge { public: String, salt: String },
    PairVerified { proof: String },
    Pending,
    Joined { fingerprint: String, device: String, token: String },
    State { panel: Option<Snapshot>, remaining_ms: Option<u64> },
    Ready,
}

fn send<T: Serialize, S: Write>(stream: &mut S, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|_| invalid("Invalid network message"))?;
    if bytes.len() >= MAX_FRAME { return Err(invalid("Network message is too large")); }
    stream.write_all(&bytes)?;
    stream.write_all(b"\n")?;
    stream.flush()
}

fn receive<T: serde::de::DeserializeOwned, S: BufRead>(stream: &mut S) -> io::Result<T> {
    let mut bytes = Vec::new();
    stream.take((MAX_FRAME + 1) as u64).read_until(b'\n', &mut bytes)?;
    if bytes.len() > MAX_FRAME || bytes.last() != Some(&b'\n') { return Err(invalid("Incomplete or oversized network message")); }
    serde_json::from_slice(&bytes).map_err(|_| invalid("Unknown or invalid network message"))
}

fn server_tls(identity: &Identity) -> io::Result<Arc<ServerConfig>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(Arc::new(ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions()
        .map_err(io::Error::other)?.with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(identity.cert.clone())], PrivatePkcs8KeyDer::from(identity.private_key.clone()).into())
        .map_err(io::Error::other)?))
}

fn host(handle: &Handle, cfg: &Config, engine: Sender<EngineMsg>) -> io::Result<()> {
    let identity = load_identity()?;
    let fingerprint = pin(&identity.cert);
    let tls = server_tls(&identity)?;
    let tcp = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PANEL_PORT))?;
    tcp.set_nonblocking(true)?;
    let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT))?;
    udp.set_nonblocking(true)?;
    let announcement = serde_json::to_vec(&HostFound { name: name(&cfg.name), fingerprint: fingerprint.clone(), address: String::new() })
        .map_err(io::Error::other)?;
    {
        let mut state = handle.state();
        state.identity = Some(identity);
        state.fingerprint = fingerprint;
    }
    handle.message("Hosting on this network".into());
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut packet = [0; 256];
    let mut greetings = HashMap::new();
    while !handle.stopped.load(Ordering::Relaxed) {
        if let Ok((len, address)) = udp.recv_from(&mut packet) {
            if matches!(address.ip(), std::net::IpAddr::V4(ip) if local_ip(ip)) && &packet[..len] == QUERY {
                let now = Instant::now();
                greetings.retain(|_, last| now.saturating_duration_since(*last) < Duration::from_millis(250));
                if greetings.len() < 64 && !greetings.contains_key(&address.ip()) {
                    greetings.insert(address.ip(), now);
                    let _ = udp.send_to(&announcement, address);
                }
            }
        }
        if let Ok((stream, address)) = tcp.accept() {
            let std::net::IpAddr::V4(ip) = address.ip() else { continue; };
            if !local_ip(ip) || count.load(Ordering::Relaxed) >= MAX_CONNECTIONS { continue; }
            count.fetch_add(1, Ordering::Relaxed);
            let worker_count = count.clone();
            let tls = tls.clone();
            let worker = handle.clone();
            let engine = engine.clone();
            if std::thread::Builder::new().name("roomguard-keypad".into()).spawn(move || {
                let _ = serve(stream, ip, tls, &worker, engine);
                worker_count.fetch_sub(1, Ordering::Relaxed);
            }).is_err() {
                count.fetch_sub(1, Ordering::Relaxed);
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

static GENERATION: AtomicU64 = AtomicU64::new(1);

fn serve(tcp: TcpStream, ip: Ipv4Addr, tls: Arc<ServerConfig>, handle: &Handle, engine: Sender<EngineMsg>) -> io::Result<()> {
    prepare(&tcp)?;
    let mut wire = BufReader::new(StreamOwned::new(ServerConnection::new(tls).map_err(io::Error::other)?, tcp));
    let (device, token) = match receive(&mut wire)? {
        Request::PairStart { public } => {
            let pending = match authenticate_pairing(&mut wire, handle, ip, &public) {
                Ok(pending) => pending,
                Err(_) => {
                    send(wire.get_mut(), &Reply::Error {
                        message: "Pairing failed. Check the six-digit code or generate a new one on the host.",
                    })?;
                    return Ok(());
                }
            };
            let _cleanup = PendingConnection { handle, id: &pending.info.id };
            if !matches!(receive(&mut wire)?, Request::Wait) {
                return Err(invalid("Invalid approval poll"));
            }
            loop {
                if Instant::now() >= pending.end || handle.stopped.load(Ordering::Relaxed) {
                    send(wire.get_mut(), &Reply::Error { message: "The approval window expired." })?;
                    return Ok(());
                }
                let decision = {
                    let mut s = handle.state();
                    match s.joins.get(&pending.info.id).map(|j| &j.decision) {
                        Some(Decision::Approved(credential)) => {
                            let credential = credential.clone();
                            s.joins.remove(&pending.info.id);
                            Some(Ok(credential))
                        }
                        Some(Decision::Pending) => None,
                        _ => Some(Err(())),
                    }
                };
                match decision {
                    Some(Ok(credential)) => {
                        send(wire.get_mut(), &Reply::Joined { fingerprint: &credential.fingerprint, device: &credential.device, token: &credential.token })?;
                        return Ok(());
                    }
                    Some(Err(())) => {
                        send(wire.get_mut(), &Reply::Error { message: "The host declined this keypad." })?;
                        return Ok(());
                    }
                    None => send(wire.get_mut(), &Reply::Pending)?,
                }
                if !matches!(receive(&mut wire)?, Request::Wait) { return Err(invalid("Invalid approval poll")); }
            }
        }
        Request::Login { device, token } => (device, token),
        _ => return Err(invalid("A keypad must join or authenticate first")),
    };
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
    let camera_allowed;
    {
        let mut s = handle.state();
        let proof = util::sha256_hex(token.as_bytes());
        let trusted = is_hex(&device, 32) && is_hex(&token, 64);
        let Some(found) = s.identity.as_ref().and_then(|i| i.devices.iter().find(|d| trusted && d.id == device && equal(&d.proof, &proof))) else {
            drop(s);
            send(wire.get_mut(), &Reply::Error { message: "This device is no longer paired." })?;
            return Ok(());
        };
        camera_allowed = found.camera;
        s.seen.insert(device.clone(), Seen { generation, at: Instant::now(), camera: None });
    }
    send(wire.get_mut(), &Reply::Ready)?;
    let mut last_poll: Option<Instant> = None;
    while !handle.stopped.load(Ordering::Relaxed) {
        let Request::Poll { revision, epoch, mut keys, camera } = receive(&mut wire)? else {
            return Err(invalid("Expected a keypad update"));
        };
        if keys.len() > 12 { return Err(invalid("Too many keypad keys")); }
        let now = Instant::now();
        if last_poll.is_some_and(|last| now.saturating_duration_since(last) < Duration::from_millis(25)) {
            return Err(invalid("Keypad updates arrived too quickly"));
        }
        last_poll = Some(now);
        let (panel, remaining_ms, sensor_changed) = {
            let mut s = handle.state();
            let Some(seen) = s.seen.get_mut(&device).filter(|it| it.generation == generation) else {
                drop(s);
                send(wire.get_mut(), &Reply::Error { message: "Keypad session ended." })?;
                return Ok(());
            };
            let camera = if camera_allowed { camera } else { None };
            let sensor_changed = seen.camera != camera;
            seen.at = now;
            seen.camera = camera;
            (s.snapshot.as_ref().filter(|pane| pane.revision != revision).cloned(),
             s.deadline.map(|at| at.saturating_duration_since(now).as_millis() as u64),
             sensor_changed)
        };
        keys.retain(|&key| key <= 21);
        if sensor_changed || !keys.is_empty() {
            let _ = engine.send(EngineMsg::LanInput { device: device.clone(), generation, epoch, keys, sensor_changed });
        }
        send(wire.get_mut(), &Reply::State { panel: panel.as_deref(), remaining_ms })?;
    }
    Ok(())
}

struct JoinStart { info: Pending, end: Instant }

struct PendingConnection<'a> {
    handle: &'a Handle,
    id: &'a str,
}

impl Drop for PendingConnection<'_> {
    fn drop(&mut self) {
        self.handle.state().joins.remove(self.id);
        self.handle.context.request_repaint();
    }
}

fn authenticate_pairing(
    wire: &mut BufReader<StreamOwned<ServerConnection, TcpStream>>,
    handle: &Handle, address: Ipv4Addr, public: &str,
) -> io::Result<JoinStart> {
    let a_pub = srp_public(public)?;
    let (salt, verifier) = {
        let mut state = handle.state();
        let invite = state.invite.as_mut()
            .filter(|i| Instant::now() < i.end && i.remaining > 0)
            .ok_or_else(|| invalid("Pairing code has expired"))?;
        invite.remaining -= 1;
        (invite.salt, invite.verifier.clone())
    };
    let server = SrpServer::<Sha256>::new(&G_2048);
    let b = random_bytes::<32>()?;
    let b_pub = server.compute_public_ephemeral(&b, &verifier);
    let exchange = server.process_reply(&b, &verifier, &a_pub).map_err(|_| invalid("Invalid pairing parameters"))?;
    send(wire.get_mut(), &Reply::PairChallenge {
        public: &util::hex_encode(&b_pub), salt: &util::hex_encode(&salt),
    })?;
    let Request::PairProof { proof, name, camera } = receive(wire)? else {
        return Err(invalid("Expected pairing proof"));
    };
    let proof = is_hex(&proof, 64).then(|| util::hex_decode(&proof)).flatten()
        .ok_or_else(|| invalid("Invalid pairing proof"))?;
    exchange.verify_client(&proof).map_err(|_| invalid("Incorrect pairing code"))?;
    let pending = begin_join(handle, &salt, &name, camera, address)?;
    send(wire.get_mut(), &Reply::PairVerified { proof: &util::hex_encode(exchange.proof()) })?;
    Ok(pending)
}

fn begin_join(handle: &Handle, salt: &[u8; 16], label: &str, camera: bool, address: Ipv4Addr) -> io::Result<JoinStart> {
    let now = Instant::now();
    let mut s = handle.state();
    s.joins.retain(|_, p| now < p.end);
    let actual = s.invite.as_ref().filter(|i| now < i.end);
    if !actual.is_some_and(|i| i.salt == *salt) || s.joins.len() >= 4 {
        return Err(invalid("Invalid or expired pairing request"));
    }
    let info = Pending { id: secret(16)?, name: name(label), camera, address };
    s.invite = None;
    let end = now + INVITE_TIME;
    s.joins.insert(info.id.clone(), Join { info: info.clone(), end, decision: Decision::Pending });
    handle.context.request_repaint();
    Ok(JoinStart { info, end })
}

#[derive(Debug)]
struct Pinned(Option<String>);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if self.0.as_ref().is_none_or(|expected| equal(&pin(end_entity.as_ref()), expected)) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
        }
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, signature, &rustls::crypto::ring::default_provider().signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, signature, &rustls::crypto::ring::default_provider().signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

type ClientWire = BufReader<StreamOwned<ClientConnection, TcpStream>>;

fn connect(address: &str, fingerprint: &str) -> io::Result<ClientWire> {
    let ip = address.trim().parse::<Ipv4Addr>().map_err(|_| invalid("Enter the host's local IPv4 address"))?;
    if !local_ip(ip) || !is_hex(fingerprint, 32) { return Err(invalid("A local address and valid host fingerprint are required")); }
    connect_to((ip, PANEL_PORT).into(), fingerprint)
}

fn connect_to(address: SocketAddr, fingerprint: &str) -> io::Result<ClientWire> {
    connect_with(address, Some(fingerprint))
}

fn connect_with(address: SocketAddr, fingerprint: Option<&str>) -> io::Result<ClientWire> {
    let tls = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions().map_err(io::Error::other)?
        .dangerous().with_custom_certificate_verifier(Arc::new(Pinned(fingerprint.map(str::to_owned)))).with_no_client_auth();
    let server = ServerName::try_from("roomguard.local").map_err(io::Error::other)?;
    let tcp = socket(address)?;
    Ok(BufReader::new(StreamOwned::new(ClientConnection::new(Arc::new(tls), server).map_err(io::Error::other)?, tcp)))
}

fn discover() -> Vec<HostFound> {
    let Ok(udp) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { return Vec::new(); };
    if udp.set_broadcast(true).is_err() || udp.set_read_timeout(Some(Duration::from_millis(100))).is_err() { return Vec::new(); }
    let mut destinations = HashSet::from([Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST]);
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if let if_addrs::IfAddr::V4(network) = interface.addr {
                if let Some(address) = network.broadcast { destinations.insert(address); }
            }
        }
    }
    for address in destinations { let _ = udp.send_to(QUERY, (address, DISCOVERY_PORT)); }
    let mut hosts = Vec::new();
    let mut known = HashSet::new();
    let mut bytes = [0; 512];
    let end = Instant::now() + Duration::from_millis(800);
    while Instant::now() < end && hosts.len() < MAX_CONNECTIONS {
        if let Ok((size, ip)) = udp.recv_from(&mut bytes) {
            if let Ok(mut host) = serde_json::from_slice::<HostFound>(&bytes[..size]) {
                if is_hex(&host.fingerprint, 32) && known.insert((ip.ip(), host.fingerprint.clone())) {
                    host.name = name(&host.name);
                    host.address = ip.ip().to_string();
                    hosts.push(host);
                }
            }
        }
    }
    hosts
}

fn join(handle: &Handle, address: &str, code: &str, label: &str, camera: bool) -> io::Result<Credential> {
    let code = short_code(code).ok_or_else(|| invalid("Enter the six-digit pairing code shown on the host"))?;
    let ip = address.trim().parse::<Ipv4Addr>().ok().filter(|ip| local_ip(*ip))
        .ok_or_else(|| invalid("Choose a host or enter its local IPv4 address"))?;
    let mut wire = connect_with((ip, PANEL_PORT).into(), None)?;
    let client = SrpClient::<Sha256>::new(&G_2048);
    let a = random_bytes::<32>()?;
    send(wire.get_mut(), &Request::PairStart { public: util::hex_encode(&client.compute_public_ephemeral(&a)) })?;
    let challenge = receive(&mut wire)?;
    let certs = wire.get_ref().conn.peer_certificates().ok_or_else(|| invalid("Host certificate unavailable"))?;
    let fingerprint = certs.first().map(|cert| pin(cert.as_ref())).ok_or_else(|| invalid("Host certificate unavailable"))?;
    let (public, salt) = match challenge {
        Incoming::PairChallenge { public, salt } if is_hex(&salt, 32) => (srp_public(&public)?, util::hex_decode(&salt).unwrap()),
        Incoming::Error { message } => return Err(invalid(&message)),
        _ => return Err(invalid("This host needs the six-digit pairing update")),
    };
    let exchange = client.process_reply(&a, &pairing_identity(&fingerprint), code.as_bytes(), &salt, &public)
        .map_err(|_| invalid("Invalid pairing challenge"))?;
    send(wire.get_mut(), &Request::PairProof { proof: util::hex_encode(exchange.proof()), name: name(label), camera })?;
    match receive(&mut wire)? {
        Incoming::PairVerified { proof } if is_hex(&proof, 64) => {
            let proof = util::hex_decode(&proof).ok_or_else(|| invalid("Invalid host pairing proof"))?;
            exchange.verify_server(&proof).map_err(|_| invalid("Host could not prove the pairing code"))?;
        }
        Incoming::Error { message } => return Err(invalid(&message)),
        _ => return Err(invalid("The host did not authenticate the pairing code")),
    }
    send(wire.get_mut(), &Request::Wait)?;
    let end = Instant::now() + INVITE_TIME;
    while Instant::now() < end && !handle.stopped.load(Ordering::Relaxed) {
        match receive(&mut wire)? {
            Incoming::Joined { fingerprint: verified, device, token } if equal(&verified, &fingerprint) => {
                return Ok(Credential { fingerprint, device, token })
            }
            Incoming::Pending => {
                handle.message("Waiting for approval on the host".into());
                std::thread::sleep(Duration::from_millis(550));
                send(wire.get_mut(), &Request::Wait)?;
            }
            Incoming::Error { message } => return Err(invalid(&message)),
            _ => return Err(invalid("Unexpected pairing response")),
        }
    }
    Err(invalid("Pairing timed out"))
}

fn client(handle: &Handle, cfg: &Config, commands: Receiver<ClientCmd>) {
    let mut saved: Option<(Credential, String)> = util::load_json(&data("network-keypad.json"));
    let mut wire: Option<ClientWire> = None;
    let mut reconnect = Instant::now();
    let mut discovery_at = Instant::now();
    let mut preferred = cfg.address.trim().to_owned();
    let mut revision = 0;
    let mut keys = VecDeque::new();
    let mut epoch = 0;
    let mut next_poll = Instant::now();
    handle.message(if saved.is_some() { "Connecting to the saved RoomGuard host".into() } else { "Find a host and enter its six-digit pairing code".into() });
    while !handle.stopped.load(Ordering::Relaxed) {
        if saved.is_none() && wire.is_none() && Instant::now() >= discovery_at {
            let hosts = discover();
            handle.state().hosts = hosts;
            handle.context.request_repaint();
            discovery_at = Instant::now() + Duration::from_secs(8);
        }
        let wait = if wire.is_some() { next_poll.saturating_duration_since(Instant::now()) } else { Duration::from_millis(150) };
        match commands.recv_timeout(wait) {
            Ok(ClientCmd::Discover) => {
                if wire.is_none() {
                    handle.state().hosts = discover();
                    handle.context.request_repaint();
                }
            }
            Ok(ClientCmd::Pair { address, code, name, camera }) => {
                keys.clear();
                wire = None;
                let mut s = handle.state();
                if let Some(r) = s.remote.as_mut() { r.received = Instant::now() - IO_TIMEOUT; }
                drop(s);
                match join(handle, &address, &code, &name, camera) {
                    Ok(credential) => {
                        let pair = (credential, address.clone());
                        let bytes = serde_json::to_vec(&pair);
                        if let Err(error) = bytes.map_err(io::Error::other).and_then(|b| util::write_atomic(&data("network-keypad.json"), &b)) {
                            handle.message(format!("Couldn't save the pairing · {error}"));
                            continue;
                        }
                        saved = Some(pair);
                        preferred = address;
                        wire = None;
                        revision = 0;
                        reconnect = Instant::now();
                    }
                    Err(error) => handle.message(format!("Couldn't join · {error}")),
                }
            }
            Ok(ClientCmd::Forget) => {
                match std::fs::remove_file(data("network-keypad.json")) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        handle.message(format!("Couldn't forget saved pairing · {error}"));
                        continue;
                    }
                }
                saved = None;
                wire = None;
                keys.clear();
                revision = 0;
                let mut state = handle.state();
                state.remote = None;
                state.message = "Pair this keypad with a RoomGuard host".into();
                handle.context.request_repaint();
            }
            Ok(ClientCmd::Key { key, epoch: expected, at }) if wire.is_some() && at.elapsed() < Duration::from_millis(700) && expected == epoch => {
                if keys.len() < 12 { keys.push_back(key); }
                // Deliver keystrokes without waiting for the regular state poll.
                next_poll = next_poll.min(Instant::now() + Duration::from_millis(25));
            }
            Ok(ClientCmd::Key { .. }) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if wire.is_none() && Instant::now() >= reconnect {
            reconnect = Instant::now() + Duration::from_secs(2);
            let Some((credential, previous_address)) = &saved else { continue; };
            if preferred.is_empty() { preferred.clone_from(previous_address); }
            let enter = |address: &str| -> io::Result<ClientWire> {
                let mut wire = connect(address, &credential.fingerprint)?;
                send(wire.get_mut(), &Request::Login { device: credential.device.clone(), token: credential.token.clone() })?;
                match receive(&mut wire)? {
                    Incoming::Ready => Ok(wire),
                    Incoming::Error { message } => Err(invalid(&message)),
                    _ => Err(invalid("Unexpected host login response")),
                }
            };
            let connection = enter(&preferred).or_else(|first| {
                let hosts = discover();
                let retry = hosts.iter().find(|host| host.address != preferred && equal(&host.fingerprint, &credential.fingerprint));
                if let Some(host) = retry {
                    preferred = host.address.clone();
                    enter(&preferred)
                } else {
                    Err(first)
                }
            });
            match connection {
                Ok(connected) => {
                    wire = Some(connected);
                    keys.clear();
                    revision = 0;
                    epoch = 0;
                    next_poll = Instant::now() + Duration::from_millis(30);
                    handle.message(format!("Connected to {preferred}"));
                }
                Err(error) => handle.message(format!("Waiting for host · {error}")),
            }
        }
        if Instant::now() < next_poll { continue; }
        let Some(stream) = wire.as_mut() else { continue; };
        let begin = Instant::now();
        next_poll = begin + Duration::from_millis(110);
        let camera = handle.state().camera;
        let request = Request::Poll { revision, epoch, keys: keys.drain(..).collect(), camera };
        match send(stream.get_mut(), &request).and_then(|_| receive(stream)) {
            Ok(Incoming::State { panel, remaining_ms }) => {
                let now = Instant::now();
                let mut s = handle.state();
                let panel = panel.map(Arc::new).or_else(|| s.remote.as_ref().map(|r| r.panel.clone()));
                if let Some(panel) = panel {
                    epoch = panel.epoch;
                    revision = panel.revision;
                    let remaining = remaining_ms.map(Duration::from_millis);
                    let deadline = remaining.map(|r| now + r.saturating_sub(now.saturating_duration_since(begin) / 2));
                    s.remote = Some(Remote { panel, deadline, received: now });
                }
                handle.context.request_repaint();
            }
            response => {
                keys.clear();
                wire = None;
                reconnect = Instant::now() + Duration::from_millis(500);
                handle.message(match response {
                    Ok(Incoming::Error { message }) => message,
                    _ => "Host disconnected · reconnecting".into(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Handle {
        let (tx, _rx) = mpsc::sync_channel(1);
        Handle {
            mode: Mode::Host, state: Arc::new(Mutex::new(State::default())), commands: tx,
            stopped: Arc::new(AtomicBool::new(false)), context: eframe::egui::Context::default(),
        }
    }

    fn identity() -> Identity {
        let cert = rcgen::generate_simple_self_signed(vec!["roomguard.local".into()]).unwrap();
        Identity { cert: cert.cert.der().to_vec(), private_key: cert.key_pair.serialize_der(), devices: Vec::new() }
    }

    #[test]
    fn pairing_consumes_the_invite_and_requires_six_digits() {
        let (tx, _) = mpsc::channel();
        let host = start(&Config::default(), tx, eframe::egui::Context::default());
        {
            let mut state = host.state();
            state.identity = Some(Identity { cert: Vec::new(), private_key: Vec::new(), devices: Vec::new() });
            state.fingerprint = "a".repeat(32);
        }
        let mut host = host;
        host.mode = Mode::Host;
        host.invite();
        assert!(short_code(&host.display().invite.unwrap().0).is_some());
        assert_eq!(short_code("001 234").as_deref(), Some("001234"));
        assert!(short_code("1234").is_none());
        let salt = host.state().invite.as_ref().unwrap().salt;
        assert!(begin_join(&host, &[0; 16], "Bad", false, Ipv4Addr::LOCALHOST).is_err());
        let pending = begin_join(&host, &salt, "Tablet", false, Ipv4Addr::LOCALHOST).unwrap();
        assert_eq!(host.display().pending[0].id, pending.info.id);
        assert!(host.display().invite.is_none());
        assert!(begin_join(&host, &salt, "Replay", false, Ipv4Addr::LOCALHOST).is_err());
    }

    #[test]
    fn tls_rejects_a_wrong_pin_and_only_an_approved_keypad_can_poll() {
        let host = fixture();
        let mut saved = identity();
        let fingerprint = pin(&saved.cert);
        let device = secret(16).unwrap();
        let token = secret(32).unwrap();
        saved.devices.push(Trusted {
            id: device.clone(), name: "Test keypad".into(), proof: util::sha256_hex(token.as_bytes()),
            camera: false, zone: 0, model: None,
        });
        let tls = server_tls(&saved).unwrap();
        host.state().identity = Some(saved);
        host.snapshot(Snapshot::new(&View::default(), 5, Pattern::Steady, BellPattern::Off, 12, None), Some(Instant::now() + Duration::from_secs(30)));

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        let server = host.clone();
        let join = std::thread::spawn(move || {
            for _ in 0..3 {
                let (stream, _) = listener.accept().unwrap();
                let _ = serve(stream, Ipv4Addr::LOCALHOST, tls.clone(), &server, tx.clone());
            }
        });

        let report = Request::Poll { revision: 0, epoch: 5, keys: vec![1, 2], camera: Some(CameraReport { ready: true, motion: true }) };
        let mut spoofed = connect_to(address, &"f".repeat(32)).unwrap();
        assert!(send(spoofed.get_mut(), &report).is_err());
        drop(spoofed);
        let mut stranger = connect_to(address, &fingerprint).unwrap();
        send(stranger.get_mut(), &Request::Login { device: device.clone(), token: "e".repeat(64) }).unwrap();
        assert!(matches!(receive::<Incoming, _>(&mut stranger).unwrap(), Incoming::Error { .. }));
        drop(stranger);
        let mut tablet = connect_to(address, &fingerprint).unwrap();
        send(tablet.get_mut(), &Request::Login { device, token }).unwrap();
        assert!(matches!(receive::<Incoming, _>(&mut tablet).unwrap(), Incoming::Ready));
        send(tablet.get_mut(), &report).unwrap();
        let Incoming::State { panel, remaining_ms } = receive(&mut tablet).unwrap() else { panic!("missing first snapshot"); };
        let first = panel.unwrap();
        assert_eq!(first.epoch, 5);
        assert!(remaining_ms.unwrap() <= 30_000);
        let EngineMsg::LanInput { keys, sensor_changed, .. } = rx.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("missing keypad input"); };
        assert_eq!(keys, [1, 2]);
        assert!(!sensor_changed, "keypad-only credentials cannot send motion");
        drop(tablet);
        join.join().unwrap();
    }

    #[test]
    fn frame_limits_reject_large_or_truncated_input() {
        let mut oversized = io::Cursor::new(vec![b' '; MAX_FRAME + 128]);
        assert!(receive::<Request, _>(&mut oversized).is_err());
        let mut short = io::Cursor::new(br#"{"type":"wait"}"#);
        assert!(receive::<Request, _>(&mut short).is_err());
    }
}
