use crate::bencode;
#[cfg(all(test, target_os = "linux"))]
use crate::mptcp;
use crate::network::{Link, MultipathStats, Network, Policy, Routing};
use crate::traffic::{self, Balancer, Mode, Settings};
use anyhow::{Context, Result, bail, ensure};
use async_channel::{Receiver, Sender};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, Session, SessionOptions, TorrentStats,
    TorrentStatsState, api::TorrentIdOrHash,
};
use std::{
    fs,
    io::Read,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::task::JoinHandle;

pub enum Source {
    File(PathBuf),
    Magnet(String),
}
pub enum Command {
    Load,
    Review(Source),
    Cancel,
    Start(Preview, PathBuf, Vec<usize>),
    Toggle(usize),
    Remove(usize),
    Configure(Settings),
    Connections,
    Route(Routing),
    Stop,
}
pub enum Event {
    Reading(bool),
    Review(Preview),
    Queue(Vec<Item>),
    Notice(String),
    Error(String),
    Select(usize),
    Settings(Settings),
    Connections {
        links: Vec<Link>,
        multipath: Option<MultipathStats>,
        open: bool,
        limited: bool,
    },
}

pub struct File {
    pub id: usize,
    pub name: String,
    pub size: u64,
}

pub struct Preview {
    pub name: String,
    pub hash: String,
    pub files: Vec<File>,
    multi: bool,
    data: Vec<u8>,
    peers: Vec<SocketAddr>,
}

const MAX_META: u64 = 16 * 1024 * 1024;

pub fn inspect_file(path: &Path) -> Result<Preview> {
    let file = fs::File::open(path).context("Could not open this torrent")?;
    ensure!(file.metadata()?.is_file(), "Choose a regular .torrent file");
    let mut data = Vec::new();
    file.take(MAX_META + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_META,
        "Torrent metadata exceeds 16 MiB"
    );
    ensure!(
        matches!(
            bencode::decode(&data).map_err(anyhow::Error::msg)?,
            bencode::Bencode::Dictionary(_)
        ),
        "Expected a torrent dictionary"
    );
    preview(data, Vec::new())
}

#[cfg(any(windows, test))]
fn windows_filename(name: &str) -> bool {
    // Windows also reserves device names with extensions and superscript digits.
    if name.contains(['<', '>', ':', '"', '|', '?', '*']) || name.ends_with([' ', '.']) {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|s| {
            matches!(
                s,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn valid_part(name: &str) -> bool {
    #[cfg(windows)]
    if !windows_filename(name) {
        return false;
    }
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn preview(data: Vec<u8>, peers: Vec<SocketAddr>) -> Result<Preview> {
    let meta = librqbit::torrent_from_bytes(&data).context("Expected a v1 or hybrid torrent")?;
    let hash = meta.info_hash.as_string();
    let raw = meta.info.data;
    let multi = raw.files.is_some();
    let total = if let Some(files) = &raw.files {
        files
            .iter()
            .try_fold(0u64, |sum, f| sum.checked_add(f.length))
            .context("Invalid total size")?
    } else {
        raw.length.context("Torrent is missing a length")?
    };
    ensure!(
        total > 0
            && total <= 16 * 1024u64.pow(4)
            && raw.piece_length > 0
            && total.div_ceil(u64::from(raw.piece_length)) * 20u64 == raw.pieces.0.len() as u64,
        "Invalid torrent piece count"
    );
    let info = raw.validate()?;
    let name = info
        .name()
        .context("Torrent is missing a name")?
        .into_owned();
    ensure!(valid_part(&name), "Unsafe torrent name");
    let mut files = Vec::new();
    #[cfg(any(windows, target_os = "macos"))]
    let mut paths = std::collections::HashSet::new();
    for (id, fd) in info.iter_file_details().enumerate() {
        ensure!(
            !fd.attrs().symlink && fd.filename.iter_components().all(|p| valid_part(&p)),
            "Unsafe file path"
        );
        if !fd.attrs().padding {
            let name = fd.filename.to_pathbuf().display().to_string();
            #[cfg(any(windows, target_os = "macos"))]
            ensure!(
                paths.insert(name.to_lowercase()),
                "Two files share the same name on a case-insensitive volume"
            );
            files.push(File {
                id,
                name,
                size: fd.len,
            });
        }
    }
    ensure!(!files.is_empty(), "No downloadable files");
    Ok(Preview {
        name,
        hash,
        files,
        multi,
        data,
        peers,
    })
}

// The review dialog owns file selection. Never expand an untrusted magnet's
// optional file ranges before we know how many files there are.
fn magnet(link: &str) -> Result<String> {
    ensure!(
        link.starts_with("magnet:?"),
        "Paste a magnet link starting with magnet:?"
    );
    ensure!(link.len() <= 64 * 1024, "Magnet link is too long");
    let input = url::Url::parse(link)?;
    let mut cleaned = url::Url::parse("magnet:")?;
    cleaned.query_pairs_mut().extend_pairs(
        input
            .query_pairs()
            .filter(|(key, _)| matches!(&**key, "xt" | "tr")),
    );
    ensure!(
        librqbit::Magnet::parse(cleaned.as_str())?
            .as_id20()
            .is_some(),
        "Choose a v1 or hybrid magnet"
    );
    Ok(cleaned.into())
}

async fn resolve(session: Arc<Session>, link: String) -> Result<Preview> {
    let opts = AddTorrentOptions {
        list_only: true,
        ..Default::default()
    };
    match tokio::time::timeout(
        Duration::from_secs(90),
        session.add_torrent(AddTorrent::from_url(link), Some(opts)),
    )
    .await
    .context("No metadata received. Check the network or try another source.")??
    {
        AddTorrentResponse::ListOnly(result) => {
            preview(result.torrent_bytes.to_vec(), result.seen_peers)
        }
        _ => bail!("Unable to read magnet metadata"),
    }
}

async fn start(
    session: &Arc<Session>,
    input: Preview,
    base: PathBuf,
    selected: Vec<usize>,
) -> Result<usize> {
    ensure!(
        base.is_absolute() && !selected.is_empty(),
        "Choose a folder and at least one file"
    );
    let folder = if input.multi {
        base.join(&input.name)
    } else {
        base
    };
    let target = if input.multi {
        folder.clone()
    } else {
        folder.join(&input.files[0].name)
    };
    ensure!(
        !target.try_exists()? && !target.is_symlink(),
        "{} already exists. Choose a different folder to keep your files safe.",
        target.display()
    );
    let opts = AddTorrentOptions {
        only_files: (selected.len() != input.files.len()).then_some(selected),
        output_folder: Some(
            folder
                .to_str()
                .context("Choose a UTF-8 folder name")?
                .to_owned(),
        ),
        initial_peers: Some(input.peers),
        ..Default::default()
    };
    match session
        .add_torrent(AddTorrent::from_bytes(input.data), Some(opts))
        .await?
    {
        AddTorrentResponse::Added(id, _) => Ok(id),
        _ => bail!("This torrent is already in Transfers"),
    }
}

pub struct Item {
    pub hash: String,
    pub id: usize,
    pub name: String,
    pub folder: PathBuf,
    pub stats: TorrentStats,
    pub meta: Arc<librqbit::TorrentMetadata>,
    pub selected: Option<Vec<usize>>,
    /// Which of the wanted pieces are verified, in torrent order.
    pub pieces: Pieces,
}
pub type Pieces = Option<Arc<[bool]>>;
impl Item {
    pub fn rates(&self) -> (u64, u64) {
        self.stats
            .live
            .as_ref()
            .map(|l| (l.download_speed.as_bytes(), l.upload_speed.as_bytes()))
            .unwrap_or_default()
    }
    pub fn status(&self) -> &'static str {
        match self.stats.state {
            TorrentStatsState::Initializing { .. } => "Checking",
            TorrentStatsState::Paused if self.stats.finished => "Finished",
            TorrentStatsState::Paused => "Paused",
            TorrentStatsState::Error => "Needs attention",
            TorrentStatsState::Live if self.stats.finished => "Seeding",
            TorrentStatsState::Live
                if self
                    .stats
                    .live
                    .as_ref()
                    .is_some_and(|l| l.snapshot.peer_stats.live == 0) =>
            {
                "Finding peers"
            }
            TorrentStatsState::Live => "Downloading",
        }
    }
    pub fn active(&self) -> bool {
        matches!(
            self.stats.state,
            TorrentStatsState::Live | TorrentStatsState::Initializing { .. }
        )
    }
}

fn verified(
    session: &Arc<Session>,
    id: usize,
    meta: &librqbit::TorrentMetadata,
    selected: Option<&[usize]>,
) -> Pieces {
    let (have, total) = librqbit::Api::new(session.clone(), None)
        .api_dump_haves(TorrentIdOrHash::Id(id))
        .ok()?;
    let mut wanted = vec![selected.is_none(); total as usize];
    for &file in selected.unwrap_or_default() {
        if let Some(file) = meta.file_infos.get(file) {
            wanted.get_mut(file.piece_range_usize())?.fill(true);
        }
    }
    Some(
        have.iter()
            .by_vals()
            .zip(wanted)
            .filter_map(|(have, wanted)| wanted.then_some(have))
            .collect(),
    )
}

fn options(folder: &Path, settings: Settings) -> SessionOptions {
    SessionOptions {
        persistence: Some(librqbit::SessionPersistenceConfig::Json {
            folder: Some(folder.to_owned()),
        }),
        dht: Some(librqbit::DhtSessionConfig {
            persistence: None,
            ..Default::default()
        }),
        listen: Some(librqbit::ListenerOptions::default()),
        ratelimits: settings.limits(),
        peer_limit: Some(80),
        concurrent_init_limit: Some(2),
        disable_local_service_discovery: true,
        ..Default::default()
    }
}

struct Worker {
    dir: PathBuf,
    events: Sender<Event>,
    session: Option<Arc<Session>>,
    reading: Option<JoinHandle<Result<Preview>>>,
    settings: Settings,
    quiet_until: Option<(Instant, Mode)>,
    balance: Balancer,
    active: bool,
    network: Network,
    routing: Routing,
    paths: MultipathStats,
    anchor: Option<String>,
    restore: bool,
    configured: bool,
    pieces: std::collections::HashMap<usize, ((u64, bool), Pieces)>,
}

impl Worker {
    fn emit(&self, value: Event) {
        let _ = self.events.try_send(value);
    }
    async fn session(&mut self) -> Result<Arc<Session>> {
        if let Some(session) = &self.session {
            return Ok(session.clone());
        }
        ensure!(
            self.configured,
            "Check your connection settings before starting transfers"
        );
        ensure!(
            !self.routing.manual() || self.anchor.is_some(),
            "Waiting for a selected network. Open Connections to choose another."
        );
        let mut opts = options(&self.dir, self.settings);
        // Pin listening, DHT and tracker sockets to one permitted interface.
        // The bound connector distributes outbound peer sockets separately.
        opts.bind_device_name = self.anchor.clone();
        let session = Session::new_with_opts(self.dir.clone(), opts).await?;
        self.restore = false;
        self.session = Some(session.clone());
        Ok(session)
    }

    fn connections(&self, open: bool) {
        self.emit(Event::Connections {
            links: self.network.links(),
            multipath: (self.routing == Routing::Multipath).then_some(self.paths),
            open,
            limited: self.balance.limited(),
        });
    }

    async fn routes(&mut self, change: bool) -> Result<bool> {
        // System routing works even when adapter enumeration is unavailable.
        if self.routing.manual() {
            self.network.refresh(self.routing.selection())?;
        } else if change {
            self.network.clear_selection();
        }
        let links = self.network.links();
        // Keep a working discovery interface even when another link comes up.
        let selected = links
            .iter()
            .find(|p| p.enabled && Some(&p.name) == self.anchor.as_ref())
            .or_else(|| links.iter().find(|p| p.enabled))
            .map(|p| p.name.clone());
        if change || self.anchor != selected {
            if let Some(job) = self.reading.take() {
                job.abort();
                self.emit(Event::Error(
                    "Connection changed. Open the torrent again to resume review.".into(),
                ));
            }
            if let Some(session) = self.session.take() {
                self.restore = true;
                self.active = false;
                session.stop().await;
            }
            self.anchor = selected;
            #[cfg(target_os = "linux")]
            librqbit_dualstack_sockets::set_multipath(self.routing == Routing::Multipath);
            self.paths = MultipathStats::default();
            self.balance = Balancer::default();
            self.network.reset();
            self.connections(false);
        }
        if self.restore && (!self.routing.manual() || self.anchor.is_some()) {
            self.restore = false;
            self.session().await?;
            return Ok(true);
        }
        Ok(false)
    }

    fn configure(&mut self, settings: Settings) -> Result<()> {
        if settings.mode != Mode::Quiet {
            self.quiet_until = None;
        } else if self.quiet_until.is_none() {
            self.quiet_until = Some((
                Instant::now() + Duration::from_secs(1800),
                self.settings.mode,
            ));
        }
        self.settings = settings;
        self.balance = Balancer::default();
        if let Some(s) = &self.session {
            traffic::apply(s, settings.limits());
        }
        self.emit(Event::Settings(settings));
        self.connections(false);
        let saved = Settings {
            mode: self.quiet_until.map_or(settings.mode, |(_, m)| m),
            ..settings
        };
        let tmp = self.dir.join("prefs.tmp");
        fs::write(&tmp, serde_json::to_vec(&saved)?)?;
        fs::rename(tmp, self.dir.join("prefs.json"))?;
        Ok(())
    }

    async fn handle(&mut self, cmd: Command) -> Result<()> {
        use Command::*;
        match cmd {
            Load => {
                let mut directory = fs::DirBuilder::new();
                #[cfg(unix)]
                std::os::unix::fs::DirBuilderExt::mode(&mut directory, 0o700);
                directory.recursive(true).create(&self.dir)?;
                if let Ok(bytes) = fs::read(self.dir.join("prefs.json")) {
                    self.settings = serde_json::from_slice(&bytes)
                        .context("Could not read Minnow preferences")?;
                }
                self.emit(Event::Settings(self.settings));
                self.restore = self.dir.join("session.json").exists();
                let path = self.dir.join("links.json");
                if path.try_exists()? {
                    let saved: Routing = serde_json::from_slice(&fs::read(path)?)
                        .context("Cannot read connections. Choose your networks again.")?;
                    #[cfg(not(target_os = "linux"))]
                    ensure!(
                        saved != Routing::Multipath,
                        "Multipath TCP needs Linux. Choose another mode in Connections."
                    );
                    crate::network::validate(saved.selection())?;
                    self.routing = saved;
                }
                self.configured = true;
                self.routes(true).await?;
            }
            Connections => {
                self.network.refresh(self.routing.selection())?;
                self.connections(true);
            }
            Route(policy) => {
                ensure!(
                    self.reading.is_none(),
                    "Finish the current review before switching networks"
                );
                crate::network::validate(policy.selection())?;
                let tmp = self.dir.join("links.tmp");
                fs::write(&tmp, serde_json::to_vec(&policy)?)?;
                fs::rename(tmp, self.dir.join("links.json"))?;
                let change = !self.configured || policy != self.routing;
                self.routing = policy;
                self.configured = true;
                self.routes(change).await?;
                self.connections(false);
            }
            Review(src) => {
                if self.reading.is_some() {
                    bail!("Finish or cancel the current review first")
                }
                let is_magnet = matches!(src, Source::Magnet(_));
                self.reading = Some(match src {
                    Source::File(path) => tokio::task::spawn_blocking(move || inspect_file(&path)),
                    Source::Magnet(link) => {
                        let link = magnet(&link)?;
                        tokio::spawn(resolve(self.session().await?, link))
                    }
                });
                self.emit(Event::Reading(is_magnet));
            }
            Cancel => {
                if let Some(task) = self.reading.take() {
                    task.abort();
                }
            }
            Start(preview, path, selected) => {
                let session = self.session().await?;
                let id = start(&session, preview, path, selected).await?;
                self.emit(Event::Select(id));
            }
            Remove(id) => {
                self.session()
                    .await?
                    .delete(TorrentIdOrHash::Id(id), false)
                    .await?;
                self.emit(Event::Notice("Removed from Transfers. Files kept.".into()));
            }
            Toggle(id) => {
                let session = self.session().await?;
                let h = session
                    .get(TorrentIdOrHash::Id(id))
                    .context("Transfer no longer exists")?;
                if h.is_paused() || matches!(h.stats().state, TorrentStatsState::Error) {
                    session.unpause(&h).await?;
                } else {
                    session.pause(&h).await?;
                }
            }
            Configure(settings) => self.configure(settings)?,
            Stop => unreachable!(),
        }
        Ok(())
    }

    async fn snapshot(&mut self) {
        let Some(session) = &self.session else { return };
        let handles = session.with_torrents(|it| it.map(|(_, h)| h.clone()).collect::<Vec<_>>());
        let mut items = Vec::with_capacity(handles.len());
        self.pieces
            .retain(|id, _| handles.iter().any(|h| h.id() == *id));
        for h in handles {
            let mut stats = h.stats();
            if self.settings.stop_when_done
                && stats.finished
                && stats.live.is_some()
                && session.pause(&h).await.is_ok()
            {
                stats = h.stats();
            }
            if let Some(meta) = h.metadata.load_full() {
                let selected = h.only_files();
                let checking = matches!(stats.state, TorrentStatsState::Initializing { .. });
                let progress = (stats.progress_bytes, checking);
                // Rebuild the map only after another piece has been verified.
                let pieces = match self.pieces.get(&h.id()) {
                    Some((seen, map)) if *seen == progress => map.clone(),
                    _ => {
                        let map = (!checking)
                            .then(|| verified(session, h.id(), &meta, selected.as_deref()))
                            .flatten();
                        self.pieces.insert(h.id(), (progress, map.clone()));
                        map
                    }
                };
                items.push(Item {
                    id: h.id(),
                    hash: h.info_hash().as_string(),
                    name: h.name().unwrap_or_else(|| h.info_hash().as_string()),
                    folder: h.output_folder().into(),
                    stats,
                    meta,
                    selected,
                    pieces,
                });
            }
        }
        items.sort_unstable_by_key(|i| i.id);
        let was_active = self.active;
        self.active = items.iter().any(Item::active);
        if !self.active {
            self.balance = Balancer::default();
            traffic::apply(session, self.settings.limits());
            if self.reading.is_none()
                && (self.routing.manual() || self.routing == Routing::Multipath)
            {
                self.paths = MultipathStats::default();
                self.network.reset();
            }
            if was_active {
                self.connections(false);
            }
            if items.is_empty() && self.reading.is_none() {
                session.cancellation_token().cancel();
                self.session = None;
            }
        }
        self.emit(Event::Queue(items));
    }
    fn reviewed(&self, result: Result<Preview>) {
        match result {
            Ok(preview) => {
                let duplicate = self.session.as_ref().and_then(|s| {
                    s.with_torrents(|it| {
                        it.filter(|(_, h)| h.info_hash().as_string() == preview.hash)
                            .next()
                            .map(|(id, _)| id)
                    })
                });
                if let Some(id) = duplicate {
                    self.emit(Event::Select(id));
                    self.emit(Event::Notice("Already in Transfers".into()));
                } else {
                    self.emit(Event::Review(preview));
                }
            }
            Err(e) => self.emit(Event::Error(format!("{e:#}"))),
        }
    }
}

pub async fn run(commands: Receiver<Command>, events: Sender<Event>, dir: PathBuf) {
    let network = Network::default();
    network.install();
    let mut worker = Worker {
        dir,
        events,
        session: None,
        reading: None,
        settings: Settings::default(),
        quiet_until: None,
        balance: Balancer::default(),
        active: false,
        network,
        routing: Routing::Links(Policy::default()),
        paths: Default::default(),
        anchor: None,
        restore: false,
        configured: false,
        pieces: Default::default(),
    };
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut network_error = false;
    loop {
        tokio::select! {
            cmd=commands.recv()=>{
                let Ok(cmd)=cmd else{break};
                if matches!(cmd,Command::Stop){break;}
                if let Err(e)=worker.handle(cmd).await{worker.emit(Event::Error(format!("{e:#}")));}
            }
            result=async{worker.reading.as_mut().unwrap().await},if worker.reading.is_some()=>{
                worker.reading.take();
                worker.reviewed(result.unwrap_or_else(|e|Err(e.into())));
            }
            _=ticker.tick(),if worker.active || worker.quiet_until.is_some() || worker.routing.manual()=>{
                if let Some((end,mode))=worker.quiet_until && Instant::now()>=end{
                    let _=worker.configure(Settings{mode,..worker.settings});
                }
                let mut restored=false;
                if worker.routing.manual(){
                    match worker.routes(false).await {
                        Ok(opened)=>{restored=opened; network_error=false;}
                        Err(e)=>{
                            if !network_error {worker.emit(Event::Error(format!("{e:#}")));}
                            network_error=true;
                        }
                    }
                    if worker.active || worker.reading.is_some(){worker.network.sample(worker.settings.mode==Mode::Balanced);}
                }
                if let Some(s)=&worker.session && worker.active {
                    let limited=worker.balance.limited();
                    let previous=worker.paths;
                    #[cfg(target_os = "linux")]
                    if worker.routing == Routing::Multipath {
                        worker.paths=worker.network.multipath_stats();
                    }
                    if worker.settings.mode == Mode::Balanced {
                        let links = if worker.routing.manual() { worker.network.links() } else { Vec::new() };
                        worker.balance.tick(s,worker.settings,&links,worker.paths.delayed);
                    }
                    if !worker.routing.manual() && (previous!=worker.paths || limited!=worker.balance.limited()){
                        worker.connections(false);
                    }
                }
                if worker.routing.manual() {worker.connections(false);}
                if !worker.active && !restored{continue;}
            }
        }
        worker.snapshot().await;
    }
    if let Some(task) = worker.reading {
        task.abort();
    }
    if let Some(session) = worker.session {
        session.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{sleep, timeout};

    // Only switch process-wide routing in the dedicated lab test binary.
    #[cfg(target_os = "linux")]
    async fn check_listener(disabled: bool) -> Result<()> {
        use librqbit_dualstack_sockets as sockets;
        sockets::set_multipath(true);
        let listener = sockets::TcpListener::bind_tcp("[::]:0".parse()?, Default::default())?;
        let device = sockets::BindDevice::new_from_name("lo")?;
        for (ip, bound) in [("127.0.0.1", false), ("::1", false), ("127.0.0.1", true)] {
            let addr = SocketAddr::new(ip.parse()?, listener.bind_addr().port());
            let opts = sockets::ConnectOpts {
                bind_device: bound.then_some(&device),
                source_port: None,
            };
            let mut sender = sockets::tcp_connect(addr, opts).await?;
            let (mut receiver, _) = listener.accept().await?;
            sender.write_all(b"test").await?;
            let mut data = [0; 4];
            receiver.read_exact(&mut data).await?;
            ensure!(&data == b"test");
            let mut monitor = mptcp::Monitor::default();
            monitor.track(&receiver);
            let stats = monitor.sample();
            ensure!(stats.multipath == usize::from(!bound && !disabled));
            ensure!(stats.tcp == usize::from(bound || disabled));
            drop(receiver);
            ensure!(monitor.sample() == MultipathStats::default());
        }
        sockets::set_multipath(false);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(target_os = "linux")]
    #[ignore = "run via bash scripts/link-lab.sh in isolated namespaces"]
    async fn link_lab() -> Result<()> {
        use crate::network::Role;
        let mode = std::env::var("MINNOW_LAB")?;
        let backup = mode == "--backup";
        let multi = mode.starts_with("--mptcp");
        let fallback = matches!(
            mode.as_str(),
            "--mptcp-tcp" | "--mptcp-disabled" | "--mptcp-filtered"
        );
        if multi {
            timeout(
                Duration::from_secs(4),
                check_listener(mode == "--mptcp-disabled"),
            )
            .await??;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let preview = inspect_file(&home.join("lab.torrent"))?;
        let policy = Policy::from([
            ("link1".into(), Role::Use),
            (
                "link2".into(),
                if backup { Role::Backup } else { Role::Use },
            ),
        ]);
        let (tx, commands) = async_channel::unbounded();
        let (events, rx) = async_channel::unbounded();
        let worker = tokio::spawn(run(commands, events, home.join("state")));
        tx.send(Command::Load).await?;
        let routing = if multi {
            Routing::Multipath
        } else {
            Routing::Links(policy)
        };
        tx.send(Command::Route(routing)).await?;
        tx.send(Command::Configure(Settings {
            mode: Mode::Maximum,
            ..Settings::default()
        }))
        .await?;
        tx.send(Command::Start(preview, home.join("Downloads"), vec![0]))
            .await?;
        let mut first = false;
        let mut second = false;
        let mut together = false;
        let mut negotiated = false;
        let mut plain = false;
        let mut survived = false;
        timeout(Duration::from_secs(40), async {
            loop {
                match rx.recv().await? {
                    Event::Error(e) => bail!(e),
                    Event::Queue(items) if items.iter().any(|t| t.stats.finished) => break,
                    Event::Connections {
                        multipath: Some(stats),
                        ..
                    } => {
                        eprintln!("Peer transport {stats:?}");
                        negotiated |= stats.multipath == 1 && stats.max_paths == 2;
                        survived |= negotiated && stats.multipath == 1 && stats.max_paths == 1;
                        plain |= stats.tcp == 1 && stats.multipath == 0;
                    }
                    Event::Connections { links, .. } => {
                        let active = |name: &str| {
                            links.iter().any(|l| l.name == name && l.rate[0] > 100_000)
                        };
                        first |= active("link1");
                        second |= active("link2");
                        together |= active("link1") && active("link2");
                    }
                    _ => {}
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        tx.send(Command::Stop).await?;
        worker.await?;
        if multi {
            ensure!(
                negotiated != fallback && plain == fallback,
                "unexpected peer transport"
            );
            if mode == "--mptcp-failover" {
                ensure!(survived, "did not observe the surviving path");
            }
        } else {
            ensure!(first && second && together != backup, "unexpected link use");
        }
        Ok(())
    }

    #[test]
    fn windows_paths_reject_devices_and_alternate_streams() {
        for name in [
            "AUX",
            "con.zip",
            "Com1 .txt",
            "LPT³",
            "a:b",
            "book.",
            "book ",
            "bad?",
        ] {
            assert!(!windows_filename(name));
        }
        for name in ["auxiliary", "COM10", "2026.01.iso", "Étude 1.mkv"] {
            assert!(windows_filename(name));
        }
    }

    #[test]
    fn rejects_list_and_traversal() {
        assert!(inspect_file(Path::new("test.torrent")).is_err());
        let bad =
            b"d4:infod6:lengthi1e4:name2:..12:piece lengthi16384e6:pieces20:abcdefghijklmnopqrstee"
                .to_vec();
        assert!(preview(bad, vec![]).is_err());
        for path in ["", ".", "..", "../foo", "a/b", "a\\b", "x\0x"] {
            assert!(!valid_part(path));
        }
    }

    #[test]
    fn validates_magnets_locally() {
        let url=magnet("magnet:?xt=urn:btih:1234567890123456789012345678901234567890&so=1-100000&tr=http%3A%2F%2Flocalhost%2Fa").unwrap();
        let parsed = librqbit::Magnet::parse(&url).unwrap();
        assert_eq!(parsed.trackers, ["http://localhost/a"]);
        assert!(parsed.get_select_only().is_none());
        assert!(magnet("magnet:?dn=missing").is_err());
        assert!(magnet("https://example.org").is_err());
    }

    // Return only the local test seeder. No internet access or public DHT.
    async fn tracker(port: u16) -> String {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let url = format!("http://{}/announce", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request).await;
                let body = [
                    b"d8:intervali10e5:peers6:\x7f\0\0\x01".as_slice(),
                    &port.to_be_bytes(),
                    b"e",
                ]
                .concat();
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(header.as_bytes()).await;
                let _ = socket.write_all(&body).await;
            }
        });
        url
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn local_magnet_download_and_restart() -> Result<()> {
        timeout(Duration::from_secs(35), async {
            let root = tempfile::tempdir()?;
            let session_dir = root.path().join("state");
            let out = root.path().join("downloads");
            let file = root.path().join("sample.bin");
            let data: Vec<u8> = (0..(768 * 1024 + 123)).map(|i| (i % 239) as u8).collect();
            fs::write(&file, &data)?;
            let seed = Session::new_with_opts(
                root.path().into(),
                SessionOptions {
                    dht: None,
                    disable_local_service_discovery: true,
                    disable_trackers: true,
                    ipv4_only: true,
                    listen: Some(librqbit::ListenerOptions {
                        listen_addr: (Ipv4Addr::LOCALHOST, 0).into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
            .await?;
            let url = tracker(seed.listen_addr().unwrap().port()).await;
            let (torrent, seeder) = seed
                .create_and_serve_torrent(
                    &file,
                    librqbit::CreateTorrentOptions {
                        piece_length: Some(32768),
                        trackers: vec![url],
                        ..Default::default()
                    },
                )
                .await?;
            seeder.wait_until_completed().await?;
            let torrent_file = root.path().join("example.torrent");
            fs::write(&torrent_file, torrent.as_bytes()?)?;
            let local = inspect_file(&torrent_file)?;
            let make_client = || {
                Session::new_with_opts(
                    out.clone(),
                    SessionOptions {
                        dht: None,
                        listen: None,
                        ipv4_only: true,
                        ..options(&session_dir, Settings::default())
                    },
                )
            };
            let client = make_client().await?;
            let metadata =
                resolve(client.clone(), magnet(&torrent.as_magnet().to_string())?).await?;
            assert_eq!(metadata.hash, local.hash);
            traffic::apply(
                &client,
                Settings {
                    down: 131072,
                    ..Default::default()
                }
                .limits(),
            );
            let id = start(&client, metadata, out.clone(), vec![0]).await?;
            let handle = client.get(TorrentIdOrHash::Id(id)).unwrap();
            // During initialization progress_bytes counts scanned bytes, even
            // when no piece has been downloaded yet.
            handle.wait_until_initialized().await?;
            while handle.stats().progress_bytes == 0 {
                sleep(Duration::from_millis(40)).await;
            }
            client.pause(&handle).await?;
            let downloaded = handle.stats().progress_bytes;
            assert!(downloaded > 0);
            assert!(!handle.stats().finished);
            client.stop().await;
            drop(handle);
            drop(client);
            let restored = make_client().await?;
            let handle = restored
                .get(TorrentIdOrHash::Id(id))
                .context("missing on restart")?;
            handle.wait_until_initialized().await?;
            assert!(handle.is_paused());
            assert!(handle.stats().progress_bytes >= downloaded);
            restored.unpause(&handle).await?;
            handle.wait_until_completed().await?;
            assert_eq!(fs::read(out.join("sample.bin"))?, data);
            restored.delete(TorrentIdOrHash::Id(id), false).await?;
            assert!(start(&restored, local, out.clone(), vec![0]).await.is_err());
            assert_eq!(fs::read(out.join("sample.bin"))?, data);

            let folder = root.path().join("collection");
            fs::create_dir(&folder)?;
            fs::write(folder.join("wanted.bin"), &data[..65536])?;
            fs::write(folder.join("other.bin"), &data)?;
            let (bundle, source) = seed
                .create_and_serve_torrent(
                    &folder,
                    librqbit::CreateTorrentOptions {
                        piece_length: Some(32768),
                        ..Default::default()
                    },
                )
                .await?;
            source.wait_until_completed().await?;
            fs::write(&torrent_file, bundle.as_bytes()?)?;
            let mut review = inspect_file(&torrent_file)?;
            assert!(review.multi);
            assert_eq!(review.files.len(), 2);
            let selected = review
                .files
                .iter()
                .find(|f| f.name == "wanted.bin")
                .unwrap()
                .id;
            review.peers.push(seed.listen_addr().unwrap());
            let id = start(&restored, review, out.clone(), vec![selected]).await?;
            let subset = restored.get(TorrentIdOrHash::Id(id)).unwrap();
            subset.wait_until_completed().await?;
            assert_eq!(subset.only_files(), Some(vec![selected]));
            assert!(subset.stats().progress_bytes < data.len() as u64);
            assert_eq!(fs::read(out.join("collection/wanted.bin"))?, &data[..65536]);
            Ok::<(), anyhow::Error>(())
        })
        .await?
    }
}
