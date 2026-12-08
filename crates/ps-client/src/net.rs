//! Connection to a server (remote, or the embedded listen server).

use crate::settings::Settings;
use bevy::prelude::*;
use ps_netclient::input::InputTimeline;
use ps_netclient::{ClientConfig, NetClient, Variant};
use ps_server::run::ServerHandle;
use ps_server::{ServerConfig, spawn_local};
use ps_sim::GameData;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::Instant;

#[derive(Resource)]
pub struct GameDataRes(pub Arc<GameData>);

/// Monotonic clock shared by networking and input.
#[derive(Resource)]
pub struct Clock(pub Instant);

impl Clock {
    pub fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
}

pub struct Session {
    pub client: NetClient,
    pub socket: UdpSocket,
    pub server: SocketAddr,
    pub local: Option<ServerHandle>,
    pub timeline: InputTimeline,
    pub last_cmd_end: f64,
    pub started: f64,
}

#[derive(Resource, Default)]
pub struct Net {
    pub session: Option<Session>,
    pub error: Option<String>,
    /// The practice session the local server runs, if any.
    pub practice: Option<ps_server::SessionLaunch>,
}

#[derive(Debug, Clone)]
pub struct LocalGame {
    pub map: String,
    pub profile: String,
    pub bots: u32,
    pub fill_bots: bool,
    pub difficulty: f32,
}

fn client_config(s: &Settings) -> ClientConfig {
    ClientConfig {
        name: s.name.clone(),
        variant: Variant::parse(&s.net_variant).unwrap_or_default(),
        extrapolation_horizon: s.extrapolation_ms.clamp(0.0, 60.0) / 1000.0,
        ticket: crate::ticket::load(),
        ..ClientConfig::default()
    }
}

impl Net {
    pub fn connect(&mut self, addr: &str, settings: &Settings, data: Arc<GameData>, now: f64) {
        self.disconnect(now);
        let addr = match normalize_address(addr) {
            Ok(a) => a,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let addr = addr.as_str();
        let server = match addr.to_socket_addrs().ok().and_then(|mut a| {
            a.find(|x| x.is_ipv4())
                .or_else(|| addr.to_socket_addrs().ok()?.next())
        }) {
            Some(a) => a,
            None => {
                self.error = Some(format!("adresse introuvable : {addr}"));
                return;
            }
        };
        let bind = if server.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = match UdpSocket::bind(bind) {
            Ok(s) => s,
            Err(e) => {
                self.error = Some(format!("socket UDP : {e}"));
                return;
            }
        };
        let _ = socket.set_nonblocking(true);
        self.error = None;
        self.session = Some(Session {
            client: NetClient::new(client_config(settings), data, now),
            socket,
            server,
            local: None,
            timeline: InputTimeline::default(),
            last_cmd_end: now,
            started: now,
        });
    }

    pub fn host(&mut self, g: &LocalGame, settings: &Settings, data: Arc<GameData>, now: f64) {
        self.disconnect(now);
        let cfg = ServerConfig {
            map: g.map.clone(),
            profile: g.profile.clone(),
            bots: g.bots,
            fill_with_bots: g.fill_bots,
            bot_difficulty: g.difficulty,
            replay_dir: Some(crate::settings::config_dir().join("replays")),
            ..ServerConfig::default()
        };
        match spawn_local(cfg, data.clone()) {
            Ok(h) => {
                let addr = h.addr.to_string();
                self.connect(&addr, settings, data, now);
                if let Some(s) = &mut self.session {
                    s.local = Some(h);
                }
            }
            Err(e) => self.error = Some(format!("serveur local : {e}")),
        }
    }

    /// Starts a practice session (playback, Replay & Retry, scenario) on a
    /// local server and joins it. Never a match: the server records it with
    /// its origin and no identity.
    pub fn practice(
        &mut self,
        launch: ps_server::SessionLaunch,
        settings: &Settings,
        data: Arc<GameData>,
        now: f64,
    ) {
        self.disconnect(now);
        let cfg = ServerConfig {
            listen_host: true,
            bots: 0,
            fill_with_bots: false,
            replay_dir: Some(
                crate::settings::config_dir()
                    .join("replays")
                    .join("practice"),
            ),
            session: Some(launch.clone()),
            ..ServerConfig::default()
        };
        match spawn_local(cfg, data.clone()) {
            Ok(h) => {
                let addr = h.addr.to_string();
                self.connect(&addr, settings, data, now);
                if let Some(s) = &mut self.session {
                    s.local = Some(h);
                }
                self.practice = Some(launch);
            }
            Err(e) => self.error = Some(format!("session d'entraînement : {e}")),
        }
    }

    /// During a playback: restarts the local server on the same replay as a
    /// Replay & Retry at the tick being watched, `slot` given to this client.
    pub fn takeover(
        &mut self,
        slot: u8,
        reactive: bool,
        settings: &Settings,
        data: Arc<GameData>,
        now: f64,
    ) {
        let Some(ps_server::SessionLaunch::Playback { replay, .. }) = self.practice.clone() else {
            self.error = Some("replay_takeover : aucune relecture en cours".into());
            return;
        };
        let Some(tick) = self
            .session
            .as_ref()
            .and_then(|s| s.client.latest())
            .map(|s| s.tick)
        else {
            self.error = Some("replay_takeover : pas encore d'image du serveur".into());
            return;
        };
        let launch = ps_server::SessionLaunch::Retry {
            replay,
            tick,
            slot,
            opponents: if reactive { "reactive" } else { "recorded" }.into(),
        };
        self.practice(launch, settings, data, now);
    }

    pub fn disconnect(&mut self, now: f64) {
        if let Some(mut s) = self.session.take() {
            for p in s.client.leave(now) {
                let _ = s.socket.send_to(&p, s.server);
            }
            if let Some(h) = s.local.take() {
                h.shutdown();
            }
        }
        self.practice = None;
    }
}

/// Receives datagrams (runs first every frame).
pub fn receive(mut net: ResMut<Net>, clock: Res<Clock>) {
    let now = clock.now();
    let Some(s) = &mut net.session else { return };
    let mut buf = [0u8; 2048];
    loop {
        match s.socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                if from == s.server {
                    s.client.receive(&buf[..n], now);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            // ICMP port unreachable on Windows: the server is not there (yet).
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => continue,
            Err(_) => break,
        }
    }
    let failed = match s.client.state() {
        ps_transport::ClientState::Rejected(r) => Some(format!("connexion refusée : {r}")),
        ps_transport::ClientState::TimedOut => {
            Some("délai de connexion dépassé (serveur injoignable ?)".to_string())
        }
        _ => None,
    };
    let kicked = s.client.kicked.clone();
    if let Some(e) = failed.or(kicked) {
        net.error = Some(e);
        net.disconnect(now);
    }
}

/// Produces the commands due this frame, then flushes (runs after input).
pub fn send(mut net: ResMut<Net>, clock: Res<Clock>) {
    let now = clock.now();
    let Some(s) = &mut net.session else { return };
    let n = s.client.commands_due(now);
    if n > 0 {
        // The n commands share the time elapsed since the last one: every input
        // transition up to `now` lands in a command, at its position in time.
        let start0 = s.last_cmd_end.max(now - 0.25);
        let span = (now - start0) / n as f64;
        for k in 0..n {
            let start = start0 + span * k as f64;
            let end = if k + 1 == n { now } else { start + span };
            let cmd = s.timeline.build(start, end);
            s.client.push_cmd(cmd, now);
        }
        s.last_cmd_end = now;
    }
    for p in s.client.poll(now) {
        let _ = s.socket.send_to(&p, s.server);
    }
}

/// Port of the dedicated server when the address gives none.
pub const DEFAULT_PORT: u16 = 27015;

/// Cleans up a typed or pasted server address and checks its form, without any
/// DNS lookup: drops every whitespace character (stray spaces, line breaks), adds
/// [`DEFAULT_PORT`] when missing and brackets a bare IPv6 address. Accepts
/// `1.2.3.4[:port]`, `[v6]:port`, a bare IPv6 address and `host.name[:port]`.
pub fn normalize_address(raw: &str) -> Result<String, String> {
    use std::net::IpAddr;
    let a: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if a.is_empty() {
        return Err("adresse vide : saisissez hôte:port (ex. 127.0.0.1:27015)".into());
    }
    if a.parse::<SocketAddr>().is_ok() {
        return Ok(a);
    }
    if let Ok(ip) = a.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT).to_string());
    }
    let invalid =
        || format!("adresse invalide : « {a} » (format attendu hôte:port, ex. 192.168.1.10:27015)");
    let (host, port) = match a.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .ok_or_else(invalid)?,
        ),
        None => (a.as_str(), DEFAULT_PORT),
    };
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.len() > 253 || !host.split('.').all(label_ok) {
        return Err(invalid());
    }
    Ok(format!("{host}:{port}"))
}

#[cfg(test)]
mod address_tests {
    use super::normalize_address as n;

    #[test]
    fn accepts_the_supported_forms() {
        assert_eq!(n("192.168.1.10:27015").unwrap(), "192.168.1.10:27015");
        assert_eq!(n("  127.0.0.1:27015\r\n").unwrap(), "127.0.0.1:27015");
        assert_eq!(
            n("play.example.com:27015").unwrap(),
            "play.example.com:27015"
        );
        assert_eq!(n("localhost").unwrap(), "localhost:27015");
        assert_eq!(n("10.0.0.2").unwrap(), "10.0.0.2:27015");
        assert_eq!(n("[::1]:27016").unwrap(), "[::1]:27016");
        assert_eq!(n("::1").unwrap(), "[::1]:27015");
    }

    #[test]
    fn rejects_malformed_addresses() {
        for bad in [
            "",
            "   ",
            "host:",
            "host:0",
            "host:99999",
            "a..b:1",
            "-a.com:1",
            "bad_host:1",
            "1.2.3.4:x",
        ] {
            assert!(n(bad).is_err(), "{bad:?}");
        }
    }
}

/// A practice session asked on the command line (`--play-replay`,
/// `--retry-replay`, `--play-scenario`): the website prints these commands.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct PendingPractice(pub ps_server::SessionLaunch);

impl PendingPractice {
    pub fn from_args(args: &[String]) -> Result<Option<PendingPractice>, String> {
        let get = |k: &str| {
            args.iter()
                .position(|a| a == k)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        let num = |k: &str| -> Result<Option<u32>, String> {
            get(k)
                .map(|v| {
                    v.parse::<u32>()
                        .map_err(|_| format!("{k} : entier attendu, pas « {v} »"))
                })
                .transpose()
        };
        if let Some(file) = get("--play-scenario") {
            return Ok(Some(PendingPractice(ps_server::SessionLaunch::Scenario {
                file: file.into(),
            })));
        }
        if let Some(replay) = get("--retry-replay") {
            let tick = num("--tick")?.ok_or("--retry-replay : --tick N attendu")?;
            let slot = num("--slot")?.ok_or("--retry-replay : --slot S attendu")?;
            let opponents = get("--opponents").unwrap_or_else(|| "recorded".into());
            if !matches!(opponents.as_str(), "recorded" | "reactive") {
                return Err("--opponents : recorded ou reactive".into());
            }
            return Ok(Some(PendingPractice(ps_server::SessionLaunch::Retry {
                replay: replay.into(),
                tick,
                slot: u8::try_from(slot)
                    .ok()
                    .filter(|s| *s <= 31)
                    .ok_or("--slot : 0 à 31")?,
                opponents,
            })));
        }
        if let Some(replay) = get("--play-replay") {
            return Ok(Some(PendingPractice(ps_server::SessionLaunch::Playback {
                replay: replay.into(),
                tick: num("--tick")?.unwrap_or(0),
            })));
        }
        Ok(None)
    }
}

/// Starts the session asked on the command line, once.
pub fn start_pending_practice(
    mut commands: Commands,
    pending: Option<Res<PendingPractice>>,
    mut net: ResMut<Net>,
    clock: Res<Clock>,
    data: Res<GameDataRes>,
    settings: Res<Settings>,
    mut screen: ResMut<crate::game::Screen>,
) {
    let Some(p) = pending else { return };
    net.practice(p.0.clone(), &settings, data.0.clone(), clock.now());
    if net.session.is_some() {
        *screen = crate::game::Screen::Game;
    }
    commands.remove_resource::<PendingPractice>();
}

#[cfg(test)]
mod practice_tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn command_line_practice_sessions() {
        assert_eq!(PendingPractice::from_args(&args("ps")).unwrap(), None);
        assert_eq!(
            PendingPractice::from_args(&args(
                "ps --retry-replay m.psrp --tick 900 --slot 3 --opponents reactive"
            ))
            .unwrap()
            .unwrap()
            .0,
            ps_server::SessionLaunch::Retry {
                replay: "m.psrp".into(),
                tick: 900,
                slot: 3,
                opponents: "reactive".into()
            }
        );
        assert!(PendingPractice::from_args(&args("ps --retry-replay m.psrp --slot 3")).is_err());
        assert!(
            PendingPractice::from_args(&args("ps --retry-replay m.psrp --tick 1 --slot 99"))
                .is_err()
        );
        assert_eq!(
            PendingPractice::from_args(&args("ps --play-replay m.psrp"))
                .unwrap()
                .unwrap()
                .0,
            ps_server::SessionLaunch::Playback {
                replay: "m.psrp".into(),
                tick: 0
            }
        );
        assert_eq!(
            PendingPractice::from_args(&args("ps --play-scenario s.json"))
                .unwrap()
                .unwrap()
                .0,
            ps_server::SessionLaunch::Scenario {
                file: "s.json".into()
            }
        );
    }
}
