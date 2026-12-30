//! macOS Bonjour. A proxy registration uses a synthetic hostname and the exact
//! bound IP, so neither the team name nor a machine name is in the service.
use std::io::{BufRead, BufReader, Read};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::{Fingerprint, local};

const SERVICE: &str = "_figcraft._tcp";
const MISSING: &str = "Offline team not found on this network";

pub(super) fn instance(pin: &Fingerprint) -> String {
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&pin[..16]);
    format!("fc-{:032x}", u128::from_be_bytes(bytes))
}

fn command() -> Command {
    let mut cmd = Command::new("/usr/bin/dns-sd");
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) struct Publication {
    registration: Command,
    child: Option<Process>,
    next: Instant,
}

impl Publication {
    pub(super) fn new(pin: Fingerprint, addr: SocketAddr) -> Option<Self> {
        if !local(addr.ip()) || addr.ip().is_loopback() {
            return None;
        }
        Some(Self { registration: registration(command(), &pin, addr), child: None, next: Instant::now() })
    }

    // Called on the listener thread. The time limit also bounds orphaned
    // announcements if the app crashes. Direct invites work without Bonjour.
    pub(super) fn maintain(&mut self) {
        let now = Instant::now();
        if now < self.next {
            return;
        }
        self.next = now + Duration::from_secs(1);
        if let Some(process) = &mut self.child
            && matches!(process.0.try_wait(), Ok(None))
        {
            return;
        }
        self.child = None;
        self.child = self.registration.spawn().ok().map(Process);
    }
}

fn registration(mut cmd: Command, pin: &Fingerprint, addr: SocketAddr) -> Command {
    let id = instance(pin);
    cmd.args([
        "-t",
        "300",
        "-P",
        &id,
        SERVICE,
        "local.",
        &addr.port().to_string(),
        &format!("{id}.local."),
        &addr.ip().to_string(),
        &format!("addr={addr}"),
    ]);
    cmd
}

fn endpoint(line: &str, loopback: bool) -> Option<SocketAddr> {
    // dns-sd prints shell-escaped brackets around IPv6 literals.
    let text = line.trim().strip_prefix("addr=")?;
    let addr: SocketAddr = text.replace(r"\[", "[").replace(r"\]", "]").parse().ok()?;
    (addr.port() != 0 && local(addr.ip()) && addr.ip().is_loopback() == loopback).then_some(addr)
}

pub(super) fn lookup(pin: &Fingerprint, loopback: bool) -> Result<SocketAddr, String> {
    let mut cmd = command();
    if loopback {
        cmd.arg("-lo");
    }
    let mut process =
        Process(cmd.args(["-t", "3", "-L", &instance(pin), SERVICE, "local."]).stdout(Stdio::piped()).spawn().map_err(|e| e.to_string())?);
    let stdout = process.0.stdout.take().ok_or(MISSING)?;
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("offline-bonjour".into())
        .spawn(move || {
            // Cap untrusted DNS output before line buffering.
            for line in BufReader::new(stdout.take(64 * 1024)).lines().map_while(Result::ok) {
                if let Some(addr) = endpoint(&line, loopback) {
                    let _ = tx.send(addr);
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(4)).map_err(|_| MISSING.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offline::{Role, address, discover, exchange, host_with_role, team_key};
    use std::sync::Arc;

    #[test]
    fn dns_records_cannot_redirect_to_public_or_loopback_addresses() {
        for line in ["addr=203.0.113.1:80", "addr=[::1]:80", "addr=127.0.0.1:80", "addr=10.1.2.3:0", "addr=10.1.2.3:80 token=bad"] {
            assert!(endpoint(line, false).is_none());
        }
        assert!(endpoint(" addr=10.1.2.3:80", false).is_some());
    }

    #[test]
    fn local_only_bonjour_recovers_moved_host_and_authenticates() {
        let first = host_with_role("127.0.0.1".parse().unwrap(), None, Arc::new(|_, data| Ok(data))).unwrap();
        let invite = first.invite_for(Role::Commenter);
        let saved = first.secret();
        let original_port = address(&invite).unwrap().port();
        first.close_and_wait();
        let _occupied = std::net::TcpListener::bind(("::1", original_port)).unwrap();
        let moved = host_with_role(
            "::1".parse().unwrap(),
            Some(&saved),
            Arc::new(|role, data| {
                assert_eq!(role, Role::Commenter);
                Ok(data)
            }),
        )
        .unwrap();
        assert!(Publication::new(moved.invite.pin, moved.invite.addr).is_none());
        let mut cmd = command();
        cmd.arg("-lo");
        let _service = Process(registration(cmd, &moved.invite.pin, moved.invite.addr).spawn().unwrap());
        let found = discover(&invite).unwrap();
        assert_ne!(address(&found), address(&invite));
        assert_eq!(address(&found).unwrap(), moved.invite.addr);
        assert_ne!(moved.invite.addr.port(), original_port);
        assert_eq!(team_key(&found), team_key(&invite));
        assert_eq!(exchange(&found, b"moved").unwrap(), b"moved");
    }
}
