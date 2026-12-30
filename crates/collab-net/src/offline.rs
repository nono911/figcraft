//! Direct offline team exchanges. One request per pinned TLS connection. The
//! host challenges the invite holder before accepting a length or any data.
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::hmac;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::cert::{self, Fingerprint, SessionCert};
use crate::net::{self, Duplex};
use crate::tls;

#[cfg(target_os = "macos")]
mod bonjour;

const LIMIT: usize = 256 * 1024 * 1024;
const AUTH: Duration = Duration::from_secs(5);
const TRANSFER: Duration = Duration::from_secs(90);
const INVALID: &str = "Invalid offline team invite";
const BAD_STATE: &str = "Invalid offline team host credentials";
type Handler = Arc<dyn Fn(Vec<u8>) -> Result<Vec<u8>, String> + Send + Sync>;

type RoleHandler = Arc<dyn Fn(Role, Vec<u8>) -> Result<Vec<u8>, String> + Send + Sync>;

/// Access authenticated by the host, independent of any request fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Editor,
    Commenter,
    Viewer,
}

impl Role {
    fn token(self, editor: &[u8; 32]) -> [u8; 32] {
        // Domain labels have a different length from any wire challenge.
        let label: &[u8] = match self {
            Self::Editor => return *editor,
            Self::Commenter => b"figcraft-team/v1/commenter",
            Self::Viewer => b"figcraft-team/v1/viewer",
        };
        let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, editor), label);
        let mut token = [0; 32];
        token.copy_from_slice(tag.as_ref());
        token
    }
}

fn local(ip: IpAddr) -> bool {
    ip.is_loopback()
        || match ip {
            IpAddr::V4(v4) => v4.is_private(),
            IpAddr::V6(v6) => v6.is_unique_local(),
        }
}

/// The local route's private address. No packets are sent to determine it.
pub fn local_ip() -> Result<IpAddr, String> {
    crate::lan_ip().filter(|ip| local(*ip)).ok_or_else(|| "Connect to a private network to host an offline team".into())
}

struct Invite {
    addr: SocketAddr,
    pin: Fingerprint,
    token: [u8; 32],
}

fn decode(value: &str) -> Result<[u8; 32], String> {
    B64.decode(value).map_err(|_| INVALID)?.try_into().map_err(|_| INVALID.into())
}

impl Invite {
    fn parse(value: &str) -> Result<Self, String> {
        if value.len() > 256 {
            return Err(INVALID.into());
        }
        let (addr, keys) = value.strip_prefix("figcraft-team://").and_then(|v| v.split_once('/')).ok_or(INVALID)?;
        let addr: SocketAddr = addr.parse().map_err(|_| INVALID)?;
        if !local(addr.ip()) || addr.port() == 0 {
            return Err(INVALID.into());
        }
        let (pin, token) = keys.split_once('#').ok_or(INVALID)?;
        Ok(Self { addr, pin: decode(pin)?, token: decode(token)? })
    }

    fn encode(&self) -> String {
        format!("figcraft-team://{}/{}#{}", self.addr, B64.encode(self.pin), B64.encode(self.token))
    }
}

/// The same team can move to another private address. Never reuse a working
/// copy for an invite with a different certificate or authorization token.
pub fn team_key(invite: &str) -> Result<String, String> {
    let parsed = Invite::parse(invite)?;
    Ok(format!("{}#{}", B64.encode(parsed.pin), B64.encode(parsed.token)))
}

/// Current literal endpoint without the invite credentials.
pub fn address(invite: &str) -> Result<SocketAddr, String> {
    Ok(Invite::parse(invite.trim())?.addr)
}

/// Replace only the endpoint. The next exchange still verifies the pinned certificate.
pub fn relocate(invite: &str, addr: SocketAddr) -> Result<String, String> {
    let mut parsed = Invite::parse(invite.trim())?;
    if !local(addr.ip()) || addr.port() == 0 {
        return Err(INVALID.into());
    }
    parsed.addr = addr;
    Ok(parsed.encode())
}

/// Blocking Bonjour lookup. Treat the returned endpoint as untrusted until exchange succeeds.
pub fn discover(invite: &str) -> Result<String, String> {
    let parsed = Invite::parse(invite.trim())?;
    #[cfg(target_os = "macos")]
    {
        let addr = bonjour::lookup(&parsed.pin, parsed.addr.ip().is_loopback())?;
        relocate(invite, addr)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = parsed;
        Err("Offline team discovery requires macOS".into())
    }
}

fn restore(bytes: &[u8]) -> Result<(Invite, SessionCert), String> {
    if bytes.len() > 4096 {
        return Err(BAD_STATE.into());
    }
    let mut lines = std::str::from_utf8(bytes).map_err(|_| BAD_STATE)?.lines();
    let invite = Invite::parse(lines.next().ok_or(BAD_STATE)?)?;
    let mut field = || B64.decode(lines.next().ok_or(BAD_STATE)?).map_err(|_| BAD_STATE);
    let der = field()?;
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(field()?));
    let sha256 = cert::fingerprint(&der);
    if lines.next().is_some() || sha256 != invite.pin {
        return Err(BAD_STATE.into());
    }
    Ok((invite, SessionCert { cert: CertificateDer::from(der), key, sha256 }))
}

/// Dropping the host stops accepting connections and interrupts ongoing transfers.
pub struct Host {
    invite: Invite,
    secret: Vec<u8>,
    stop: mpsc::Sender<()>,
    listener: Option<JoinHandle<()>>,
}

impl Host {
    /// Share only with team members. This grants access to the team.
    pub fn invite(&self) -> String {
        self.invite.encode()
    }

    /// On a worker thread, wait for accepted writes before loading a new head
    /// on a different interface. Ordinary UI drops only signal shutdown.
    pub fn close_and_wait(mut self) {
        let _ = self.stop.send(());
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }

    /// Public DNS-SD instance label, with no credentials or document names.
    #[cfg(target_os = "macos")]
    pub fn service_label(&self) -> String {
        bonjour::instance(&self.invite.pin)
    }

    /// Grants the specified role on a role-aware host.
    pub fn invite_for(&self, role: Role) -> String {
        Invite { token: role.token(&self.invite.token), ..self.invite }.encode()
    }

    /// Includes the host private key. Keep in user-private storage.
    pub fn secret(&self) -> Vec<u8> {
        self.secret.clone()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

/// Start a new host or resume its saved identity, preferring the original port.
pub fn host(bind: IpAddr, saved: Option<&[u8]>, handler: Handler) -> Result<Host, String> {
    host_with_role(
        bind,
        saved,
        Arc::new(move |role, data| {
            if role != Role::Editor {
                return Err("An editor invite is required".into());
            }
            handler(data)
        }),
    )
}

/// Resume credentials across private network changes. The handler enforces the authenticated role.
pub fn host_with_role(bind: IpAddr, saved: Option<&[u8]>, handler: RoleHandler) -> Result<Host, String> {
    if !local(bind) {
        return Err("Choose a private LAN or loopback address".into());
    }
    let (mut invite, cert) = match saved {
        Some(bytes) => restore(bytes)?,
        None => {
            let cert = cert::generate()?;
            let mut token = [0; 32];
            getrandom::fill(&mut token).map_err(|e| e.to_string())?;
            (Invite { addr: SocketAddr::new(bind, 0), pin: cert.sha256, token }, cert)
        }
    };
    invite.addr.set_ip(bind);
    let config = cert::server_config(&cert)?;
    // A just-dropped host may still be releasing this port on its worker.
    let deadline = Instant::now() + Duration::from_millis(500);
    let listener = loop {
        match TcpListener::bind(invite.addr) {
            Ok(socket) => break socket,
            Err(e) if saved.is_some() && e.kind() == io::ErrorKind::AddrInUse => {
                if Instant::now() >= deadline {
                    // Keep the selected interface and credentials. Publish and save
                    // the actual endpoint below so old links can rediscover it.
                    break TcpListener::bind((bind, 0)).map_err(|e| e.to_string())?;
                }
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    invite.addr = listener.local_addr().map_err(|e| e.to_string())?;
    let secret = format!("{}\n{}\n{}", invite.encode(), B64.encode(cert.cert.as_ref()), B64.encode(cert.key.secret_der())).into_bytes();
    let keys = [Role::Editor, Role::Commenter, Role::Viewer].map(|role| (role, hmac::Key::new(hmac::HMAC_SHA256, &role.token(&invite.token))));
    #[cfg(target_os = "macos")]
    let mut publication = bonjour::Publication::new(invite.pin, invite.addr);
    let (stop, rx) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("offline-team".into())
        .spawn(move || {
            let mut active: Vec<(TcpStream, JoinHandle<()>)> = Vec::new();
            while rx.try_recv() == Err(mpsc::TryRecvError::Empty) {
                #[cfg(target_os = "macos")]
                if let Some(service) = &mut publication {
                    service.maintain();
                }
                active.retain(|(_, worker)| !worker.is_finished());
                if (active.len() == 4 || !accept(&listener, &config, &keys, &handler, &mut active))
                    && rx.recv_timeout(Duration::from_millis(40)).is_ok()
                {
                    break;
                }
            }
            drop(listener);
            #[cfg(target_os = "macos")]
            drop(publication);
            for (socket, _) in &active {
                net::shutdown(socket);
            }
            for (_, worker) in active {
                let _ = worker.join();
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(Host { invite, secret, stop, listener: Some(worker) })
}

fn accept(
    listener: &TcpListener,
    config: &Arc<rustls::ServerConfig>,
    keys: &[(Role, hmac::Key); 3],
    handler: &RoleHandler,
    active: &mut Vec<(TcpStream, JoinHandle<()>)>,
) -> bool {
    let Ok((stream, peer)) = listener.accept() else {
        return false;
    };
    if !local(peer.ip()) {
        return true;
    }
    let Ok(socket) = stream.try_clone() else {
        return false;
    };
    let (config, keys, handler) = (config.clone(), keys.clone(), handler.clone());
    if let Ok(worker) = thread::Builder::new().spawn(move || {
        let _ = serve(stream, config, keys, handler);
    }) {
        active.push((socket, worker));
    }
    true
}

fn serve(stream: TcpStream, config: Arc<rustls::ServerConfig>, keys: [(Role, hmac::Key); 3], handler: RoleHandler) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(AUTH))?;
    let deadline = Instant::now() + AUTH;
    let tls = tls::accept(&stream, config, deadline)?;
    let (mut wire, _, socket) = Duplex::split(stream, Some(tls))?;
    wire.read_until(Some(deadline));
    let mut challenge = [0; 32];
    getrandom::fill(&mut challenge).map_err(io::Error::other)?;
    wire.write_all(&challenge)?;
    let mut proof = [0; 32];
    wire.read_exact(&mut proof)?;
    let Some((role, _)) = keys.iter().find(|(_, key)| hmac::verify(key, &challenge, &proof).is_ok()) else {
        return wire.write_all(&[1]);
    };
    wire.write_all(&[0])?;
    socket.set_write_timeout(Some(TRANSFER))?;
    let request = receive(&mut wire)?;
    match handler(*role, request) {
        Ok(data) if data.len() <= LIMIT => reply(&mut wire, 0, &data),
        Ok(_) => reply(&mut wire, 1, b"Offline team reply too large"),
        Err(reason) => reply(&mut wire, 1, reason.as_bytes()),
    }
}

fn reply(wire: &mut Duplex, status: u8, bytes: &[u8]) -> io::Result<()> {
    wire.write_all(&[status])?;
    send(wire, bytes)
}

fn send(wire: &mut Duplex, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > LIMIT {
        return Err(io::Error::other("Offline team message too large"));
    }
    wire.write_all(&(bytes.len() as u32).to_be_bytes())?;
    for chunk in bytes.chunks(64 * 1024) {
        wire.write_all(chunk)?;
    }
    Ok(())
}

fn receive(wire: &mut Duplex) -> io::Result<Vec<u8>> {
    wire.read_until(Some(Instant::now() + TRANSFER));
    let mut size = [0; 4];
    wire.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > LIMIT {
        return Err(io::Error::other("Offline team message too large"));
    }
    let mut body = Vec::new();
    wire.take(size as u64).read_to_end(&mut body)?;
    if body.len() != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(body)
}

/// Stop one sequential exchange worker. Cancellation is permanent across clones.
#[derive(Default, Clone)]
pub struct Cancellation(Arc<WorkerState>);

#[derive(Default)]
struct WorkerState {
    stopped: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

impl Cancellation {
    /// Interrupt active I/O without waiting for the worker. An in-progress
    /// connect is bounded by the authentication timeout.
    pub fn cancel(&self) {
        self.0.stopped.store(true, Ordering::Release);
        // Only registration and cleanup can hold this lock on the worker.
        // Registration checks the flag again after releasing the lock.
        if let Ok(mut slot) = self.0.socket.try_lock()
            && let Some(socket) = slot.take()
        {
            net::shutdown(&socket);
        }
    }

    pub fn cancelled(&self) -> bool {
        self.0.stopped.load(Ordering::Acquire)
    }

    fn check(&self) -> io::Result<()> {
        if self.cancelled() {
            return Err(io::Error::other("Offline team exchange cancelled"));
        }
        Ok(())
    }

    fn register(&self, stream: &TcpStream) -> io::Result<Registration<'_>> {
        let socket = stream.try_clone()?;
        *self.0.socket.lock().unwrap_or_else(|e| e.into_inner()) = Some(socket);
        let registration = Registration(&self.0.socket);
        self.check()?;
        Ok(registration)
    }
}

struct Registration<'a>(&'a Mutex<Option<TcpStream>>);

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// Send one opaque request and receive its reply, with no DNS or relay.
pub fn exchange(invite: &str, request: &[u8]) -> Result<Vec<u8>, String> {
    exchange_cancellable(invite, request, &Cancellation::default())
}

/// Like exchange, with cancellation shared by successive requests on one worker.
pub fn exchange_cancellable(invite: &str, request: &[u8], cancel: &Cancellation) -> Result<Vec<u8>, String> {
    cancel.check().map_err(|e| e.to_string())?;
    let invite = Invite::parse(invite.trim())?;
    let stream = TcpStream::connect_timeout(&invite.addr, AUTH).map_err(|e| e.to_string())?;
    let _registration = cancel.register(&stream).map_err(|e| e.to_string())?;
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(AUTH)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(AUTH)).map_err(|e| e.to_string())?;
    let tls = tls::handshake_pinned(&stream, &invite.addr.to_string(), &invite.pin)?;
    transact(stream, tls, &invite.token, request, cancel).map_err(|e| e.to_string())
}

fn transact(stream: TcpStream, tls: tls::Tls, token: &[u8], request: &[u8], cancel: &Cancellation) -> io::Result<Vec<u8>> {
    let (mut wire, _, socket) = Duplex::split(stream, Some(tls))?;
    wire.read_until(Some(Instant::now() + AUTH));
    let mut challenge = [0; 32];
    wire.read_exact(&mut challenge)?;
    cancel.check()?;
    wire.write_all(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, token), &challenge).as_ref())?;
    let mut status = [0];
    wire.read_exact(&mut status)?;
    if status != [0] {
        return Err(io::Error::other("Offline team invite rejected"));
    }
    socket.set_write_timeout(Some(TRANSFER))?;
    cancel.check()?;
    send(&mut wire, request)?;
    wire.read_until(Some(Instant::now() + TRANSFER));
    wire.read_exact(&mut status)?;
    let body = receive(&mut wire)?;
    match status {
        [0] => Ok(body),
        [1] => Err(io::Error::other(String::from_utf8_lossy(&body).into_owned())),
        _ => Err(io::Error::other("Invalid offline team reply")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

    #[test]
    fn cancelled_worker_never_connects() {
        let listener = TcpListener::bind((HERE, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let invite = Invite { addr: listener.local_addr().unwrap(), pin: [0; 32], token: [0; 32] };
        let cancel = Cancellation::default();
        cancel.clone().cancel();
        assert!(exchange_cancellable(&invite.encode(), b"", &cancel).is_err());
        assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn cancellation_interrupts_a_pending_reply() {
        let (received, started) = mpsc::channel();
        let (release, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        let server = host(
            HERE,
            None,
            Arc::new(move |data| {
                received.send(()).unwrap();
                let _ = wait.lock().unwrap().recv_timeout(TRANSFER);
                Ok(data)
            }),
        )
        .unwrap();
        let invite = server.invite();
        let cancel = Cancellation::default();
        let worker = cancel.clone();
        let (done, result) = mpsc::channel();
        let client = thread::spawn(move || {
            let _ = done.send(exchange_cancellable(&invite, b"request", &worker));
        });
        started.recv_timeout(AUTH).unwrap();
        cancel.cancel();
        assert!(result.recv_timeout(AUTH).unwrap().is_err());
        drop(release);
        client.join().unwrap();
    }

    #[test]
    fn saved_identity_keeps_existing_invites_working() {
        let first = host(HERE, None, Arc::new(Ok)).unwrap();
        let invite = first.invite();
        let saved = first.secret();
        let data = vec![0xff; 150_000];
        assert_eq!(exchange(&invite, &data).unwrap(), data);
        drop(first);
        let second = host(HERE, Some(&saved), Arc::new(|_| Err("conflict".into()))).unwrap();
        assert_eq!(second.invite(), invite);
        assert_eq!(exchange(&invite, b"").unwrap_err(), "conflict");
    }

    #[test]
    fn wrong_token_or_certificate_cannot_invoke_handler() {
        let (tx, rx) = mpsc::channel();
        let server = host(
            HERE,
            None,
            Arc::new(move |data| {
                let _ = tx.send(());
                Ok(data)
            }),
        )
        .unwrap();
        let mut invalid = Invite::parse(&server.invite()).unwrap();
        invalid.token[0] ^= 1;
        assert!(exchange(&invalid.encode(), b"").unwrap_err().contains("rejected"));
        invalid.token[0] ^= 1;
        invalid.pin[0] ^= 1;
        assert!(exchange(&invalid.encode(), b"").is_err());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn authorization_comes_from_the_proof_and_survives_restart() {
        let first = host_with_role(HERE, None, Arc::new(|_, data| Ok(data))).unwrap();
        let roles = [Role::Editor, Role::Commenter, Role::Viewer];
        let invites = roles.map(|role| first.invite_for(role));
        let saved = first.secret();
        drop(first);
        let second = host_with_role(HERE, Some(&saved), Arc::new(|role, _| Ok(format!("{role:?}").into_bytes()))).unwrap();
        for (invite, role) in invites.iter().zip(roles) {
            assert_eq!(exchange(invite, b"Editor").unwrap(), format!("{role:?}").as_bytes());
            let stale = relocate(invite, "127.0.0.1:1".parse().unwrap()).unwrap();
            assert_eq!(relocate(&stale, address(&second.invite()).unwrap()).unwrap(), *invite);
            assert!(relocate(invite, "203.0.113.1:1234".parse().unwrap()).is_err());
        }
        drop(second);
        let _legacy = host(HERE, Some(&saved), Arc::new(Ok)).unwrap();
        assert!(exchange(&invites[2], b"Editor").is_err());
    }

    #[test]
    fn occupied_saved_port_preserves_roles_and_saves_the_new_endpoint() {
        let first = host_with_role(HERE, None, Arc::new(|_, data| Ok(data))).unwrap();
        let roles = [Role::Editor, Role::Commenter, Role::Viewer];
        let links = roles.map(|role| first.invite_for(role));
        let old = first.invite.addr;
        let saved = first.secret();
        first.close_and_wait();
        let _occupied = TcpListener::bind(old).unwrap();
        let resumed = host_with_role(HERE, Some(&saved), Arc::new(|role, _| Ok(format!("{role:?}").into_bytes()))).unwrap();
        let new = resumed.invite.addr;
        assert_eq!(new.ip(), old.ip());
        assert_ne!(new.port(), old.port());
        assert_eq!(restore(&resumed.secret()).unwrap().0.addr, new);
        for (link, role) in links.iter().zip(roles) {
            let moved = relocate(link, new).unwrap();
            assert_eq!(moved, resumed.invite_for(role));
            assert_eq!(exchange(&moved, b"").unwrap(), format!("{role:?}").as_bytes());
        }
    }

    #[test]
    fn public_and_wildcard_addresses_are_refused() {
        for ip in [Ipv4Addr::UNSPECIFIED, Ipv4Addr::new(203, 0, 113, 1)] {
            let invite = Invite { addr: SocketAddr::new(ip.into(), 1234), pin: [0; 32], token: [0; 32] };
            assert!(Invite::parse(&invite.encode()).is_err());
            assert!(host(ip.into(), None, Arc::new(Ok)).is_err());
        }
    }
}
