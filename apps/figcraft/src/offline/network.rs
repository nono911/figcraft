//! Only the active team's local credentials may be used. Bonjour supplies an
//! endpoint, never authority. Persist a move only after a pinned round-trip.
use super::{
    Document, Duration, FigApp, Head, Host, Instant, IpAddr, JoinHandle, Project, Remote, Result, Review, Round, Scan, Store, Team, net, resume,
    safe, write,
};
use serde_json::Value;
use std::time::SystemTime;

pub(super) fn initial(store: &Store, invite: &mut String) -> Result<(Head, String)> {
    let connect = |target: &str| -> Result<(Head, String)> {
        let mut remote = Remote { cancel: Default::default(), store, invite: target, transferred: 0 };
        remote.fetch(&Head::default())
    };
    match connect(invite) {
        Err(e) if e.starts_with("Connection:") => {
            let (base, ticket) = super::split_link(invite)?;
            let mut moved = net::discover(base).map_err(|_| e)?;
            if !ticket.is_empty() {
                moved.push('~');
                moved.push_str(ticket);
            }
            let first = connect(&moved)?;
            *invite = moved;
            Ok(first)
        }
        other => other,
    }
}

pub(super) fn synchronize(
    mut project: Project,
    doc: &Document,
    scan: Scan,
    review: Review,
    restore: Option<String>,
    cancel: &net::Cancellation,
) -> Result<(Round, Option<String>)> {
    if restore.is_some() || project.state.host {
        return project.sync(doc, scan, review, restore, cancel).map(|round| (round, None));
    }
    // Reuse the scan after moving. A stale host may have received our push
    // before dropping the connection, so always poll its head again.
    match project.sync(doc, scan.clone(), review.clone(), None, cancel) {
        Err(e) if e.starts_with("Connection:") => {
            if cancel.cancelled() {
                return Err("Sync cancelled.".into());
            }
            let moved = net::discover(&project.state.invite).map_err(|_| e)?;
            project.state.invite = moved.clone();
            Ok((project.sync(doc, scan, review, None, cancel)?, Some(moved)))
        }
        result => result.map(|round| (round, None)),
    }
}

struct Pulse {
    cancel: net::Cancellation,
    job: JoinHandle<Result<super::wire::Presence>>,
    started: Instant,
}
pub(super) struct Network {
    last: SystemTime,
    probe: Instant,
    starting: Option<JoinHandle<Result<Host>>>,
    pulse: Option<Pulse>,
    last_person: Value,
    next_pulse: Instant,
    expires: Instant,
    pub known: Vec<String>,
    #[cfg(test)]
    pub bind: Option<IpAddr>,
    #[cfg(test)]
    pub no_route: bool,
}
impl Network {
    pub fn new() -> Self {
        let now = Instant::now();
        let last = SystemTime::now();
        Self {
            known: Vec::new(),
            last,
            probe: now,
            starting: None,
            pulse: None,
            last_person: Value::Null,
            next_pulse: now,
            expires: now,
            #[cfg(test)]
            bind: None,
            #[cfg(test)]
            no_route: false,
        }
    }
    fn route(&self) -> Result<IpAddr> {
        #[cfg(test)]
        if let Some(ip) = self.bind {
            return Ok(ip);
        }
        net::local_ip()
    }
    pub fn reset(&mut self) {
        if let Some(pulse) = self.pulse.take() {
            pulse.cancel.cancel();
        }
        self.last_person = Value::Null;
        self.next_pulse = Instant::now();
        self.expires = Instant::now();
    }
    pub fn stop(&mut self) {
        self.starting = None;
        self.reset();
    }
    // Keep the retry deadline meaningful on Macs whose monotonic timer pauses in sleep.
    pub fn woke(&mut self, now: SystemTime) -> bool {
        let elapsed = now.duration_since(self.last);
        self.last = now;
        if elapsed.map_or(true, |d| d > Duration::from_secs(12)) {
            self.probe = Instant::now();
            self.reset();
            return true;
        }
        false
    }
    #[cfg(test)]
    pub fn simulate_sleep(&mut self) {
        self.last = SystemTime::now() - Duration::from_secs(60);
    }
}

impl Team {
    pub(super) fn connectivity(&mut self, app: &mut FigApp, ctx: &egui::Context) -> Result<bool> {
        let now = Instant::now();
        if self.net.woke(SystemTime::now()) {
            self.failures = 0;
            self.next = now;
            app.set_team_peers(vec![]);
        }
        if self.status == "paused" || self.status == "error" {
            self.net.stop();
            app.set_team_peers(vec![]);
            return Ok(true);
        }
        if self.project.state.host {
            if self.net.starting.as_ref().is_some_and(|j| j.is_finished()) {
                let worker = self.net.starting.take().ok_or("Missing host worker.")?;
                let host = worker.join().map_err(|_| "Host startup interrupted.")?.map_err(|e| format!("Connection: {e}"))?;
                self.project.state.invite = host.invite();
                write(&safe(&self.project.store.0, "identity")?, &host.secret())?;
                self.project.remember()?;
                self.host = Some(host);
                self.next = now;
                self.net.probe = now + Duration::from_secs(3);
                if self.status != "conflict" {
                    self.status = "hosting";
                }
            }
            if self.net.starting.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
                return Ok(false);
            }
            if self.work.is_none() && (self.host.is_none() && self.next <= now || self.host.is_some() && self.net.probe <= now) {
                self.net.probe = now + Duration::from_secs(3);
                #[cfg(test)]
                if self.net.no_route {
                    return Err("Connection: no private route".into());
                }
                let current = net::address(&self.project.state.invite)?.ip();
                // Existing loopback teams are never advertised or exposed on the LAN.
                let bind = if current.is_loopback() {
                    #[cfg(test)]
                    {
                        self.net.bind.unwrap_or(current)
                    }
                    #[cfg(not(test))]
                    {
                        current
                    }
                } else {
                    self.net.route().map_err(|e| format!("Connection: {e}"))?
                };
                if self.host.is_none() || current != bind {
                    let old = self.host.take();
                    let project = self.project.clone();
                    let wake = ctx.clone();
                    self.net.reset();
                    self.net.starting = Some(std::thread::spawn(move || {
                        if let Some(host) = old {
                            host.close_and_wait();
                        }
                        let result = resume(&project, bind);
                        wake.request_repaint();
                        result
                    }));
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return Ok(false);
                }
            }
            if self.host.is_none() {
                ctx.request_repaint_after(self.next.saturating_duration_since(now));
                return Ok(false);
            }
        }
        if self.status != "offline" {
            self.presence(app, ctx)?;
        } else {
            app.set_team_peers(vec![]);
        }
        Ok(true)
    }

    pub(super) fn presence(&mut self, app: &mut FigApp, ctx: &egui::Context) -> Result<()> {
        let now = Instant::now();
        if self.net.expires <= now {
            app.set_team_peers(vec![]);
        }
        if self.net.pulse.as_ref().is_some_and(|p| p.job.is_finished())
            && let Some(p) = self.net.pulse.take()
            && p.started.elapsed() < Duration::from_secs(5)
        {
            let super::wire::Presence { peers, role, retained } = match p.job.join() {
                Ok(Ok(reply)) => reply,
                Ok(Err(e)) if e == super::REINVITE => return Err(e),
                _ => {
                    ctx.request_repaint_after(Duration::from_millis(200));
                    return Ok(());
                }
            };
            self.apply_role(app, &role)?;
            let previous = self.net.known.clone();
            if let Some(names) = retained {
                self.net.known.retain(|name| names.contains(&super::image_hash(name.as_bytes())));
            }
            for name in peers.iter().filter_map(|p| p["name"].as_str()).map(str::trim) {
                if self.net.known.len() < 64
                    && !name.is_empty()
                    && name.len() <= 256
                    && !name.chars().any(char::is_control)
                    && !self.net.known.iter().any(|v| v == name)
                {
                    self.net.known.push(name.to_owned());
                }
            }
            if self.net.known != previous {
                app.set_team_names(self.net.known.clone());
                let _ = self.project.store.save("names.json", &self.net.known);
            }
            app.set_team_peers(peers);
            self.net.expires = now + Duration::from_secs(5);
        }
        if self.net.pulse.is_none() && now >= self.net.next_pulse {
            let mut person = app.team_presence();
            if !person.is_object() {
                return Ok(());
            }
            person["peer"] = Value::String(self.member_id.clone());
            let changed = person != self.net.last_person;
            self.net.last_person = person.clone();
            self.net.next_pulse = now + Duration::from_millis(if changed { 180 } else { 750 });
            let store = self.project.store.clone();
            let invite = self.project.state.invite.clone();
            let wake = ctx.clone();
            let cancel = net::Cancellation::default();
            let worker = cancel.clone();
            let job = std::thread::spawn(move || {
                let reply = Remote { cancel: worker, store: &store, invite: &invite, transferred: 0 }.pulse(person);
                wake.request_repaint();
                reply
            });
            self.net.pulse = Some(Pulse { job, cancel, started: now });
        }
        let delay = if self.net.pulse.is_some() { Duration::from_millis(200) } else { self.net.next_pulse.saturating_duration_since(now) };
        ctx.request_repaint_after(delay);
        Ok(())
    }
}
