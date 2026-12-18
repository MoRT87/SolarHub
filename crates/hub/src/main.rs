use anyhow::Context;
use chrono::{DateTime, Utc};
use clap::{Parser, ValueEnum};
use solarhub_adapter_eybond::{
    run_local_server, try_take_request, try_take_response, EyebondSniffer, LocalServerConfig,
    MustSession, ParsedChunk, StreamKind,
};
use solarhub_adapter_modbus::{ModbusProfile, ModbusTcpAdapter};
use solarhub_adapter_pi30::Pi30Adapter;
use solarhub_core::{Adapter, Measurement, Store};
use solarhub_transport::{run_relay, Direction, RawEvent, RelayEndpoint};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};

mod alarms;
mod api;
mod automations;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// Relay transparente hacia la nube EyBond + captura local.
    Relay,
    /// Servidor EyBond local puro (sondea al dongle sin nube).
    Local,
}

#[derive(Debug, Parser)]
#[command(
    name = "solarhub",
    version,
    about = "Relay/servidor local EyBond + decodificación MUST + API"
)]
struct Args {
    /// Modo de funcionamiento del adaptador EyBond.
    #[arg(long, env = "SOLARHUB_MODE", value_enum, default_value_t = Mode::Relay)]
    mode: Mode,

    /// Fichero JSONL donde se guardan las tramas observadas (modo relay).
    #[arg(long, env = "SOLARHUB_RAW_LOG", default_value = "data/raw.jsonl")]
    raw_log: PathBuf,

    /// Fichero JSONL donde se guardan las medidas normalizadas.
    #[arg(long, env = "SOLARHUB_DECODED_LOG", default_value = "data/decoded.jsonl")]
    decoded_log: PathBuf,

    /// Identificador del dispositivo en las medidas normalizadas.
    #[arg(long, env = "SOLARHUB_DEVICE_ID", default_value = "inverter-01")]
    device_id: String,

    /// Base de datos SQLite (medidas normalizadas y tramas).
    #[arg(long, env = "SOLARHUB_DB", default_value = "data/solarhub.db")]
    db: PathBuf,

    /// Escucha de la API REST y dashboard web.
    #[arg(long, env = "SOLARHUB_API_LISTEN", default_value = "0.0.0.0:8000")]
    api_listen: SocketAddr,
    /// Token opcional (Bearer o ?token=) para proteger la API.
    #[arg(long, env = "SOLARHUB_API_TOKEN", default_value = "")]
    api_token: String,
    /// Usuario del dashboard (login por sesión).
    #[arg(long, env = "SOLARHUB_AUTH_USER", default_value = "admin")]
    auth_user: String,
    /// Contraseña del dashboard. Si está vacía no se pide login.
    #[arg(long, env = "SOLARHUB_AUTH_PASSWORD", default_value = "")]
    auth_password: String,
    /// Desactiva la API REST/dashboard.
    #[arg(long, env = "SOLARHUB_API_DISABLE", default_value_t = false)]
    api_disable: bool,

    /// Escucha del puerto primario (18899).
    #[arg(long, env = "SOLARHUB_PRIMARY_LISTEN", default_value = "0.0.0.0:18899")]
    primary_listen: SocketAddr,
    /// Upstream real del puerto primario (solo modo relay).
    #[arg(long, env = "SOLARHUB_PRIMARY_UPSTREAM", default_value = "iot.eybond.com:18899")]
    primary_upstream: String,

    /// Escucha del puerto secundario (38899).
    #[arg(long, env = "SOLARHUB_SECONDARY_LISTEN", default_value = "0.0.0.0:38899")]
    secondary_listen: SocketAddr,
    /// Upstream real del puerto secundario (solo modo relay).
    #[arg(long, env = "SOLARHUB_SECONDARY_UPSTREAM", default_value = "iot3.eybond.com:38899")]
    secondary_upstream: String,

    /// Desactiva el segundo listener.
    #[arg(long, env = "SOLARHUB_SECONDARY_DISABLE", default_value_t = false)]
    secondary_disable: bool,

    /// Intervalo de sondeo en modo local (segundos).
    #[arg(long, env = "SOLARHUB_POLL_INTERVAL_SECS", default_value_t = 60)]
    poll_interval_secs: u64,

    /// Fichero JSON de dispositivos adicionales (adaptadores PI30/Modbus).
    #[arg(long, env = "SOLARHUB_DEVICES_CONFIG", default_value = "data/devices.json")]
    devices_config: PathBuf,

    /// Fichero JSON de reglas de alarma y webhook opcional.
    #[arg(long, env = "SOLARHUB_ALARMS_CONFIG", default_value = "data/alarms.json")]
    alarms_config: PathBuf,

    /// Fichero JSON de automatizaciones.
    #[arg(long, env = "SOLARHUB_AUTOMATIONS_CONFIG", default_value = "data/automations.json")]
    automations_config: PathBuf,
}

#[derive(Debug, Default, Deserialize)]
struct DevicesFile {
    #[serde(default)]
    devices: Vec<DeviceCfg>,
}

#[derive(Debug, Deserialize)]
struct DeviceCfg {
    id: String,
    adapter: String,
    address: String,
    #[serde(default)]
    poll_interval_secs: Option<u64>,
    #[serde(default)]
    brand: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    profile_file: Option<String>,
    #[serde(default)]
    profile: Option<serde_json::Value>,
}

pub type AdapterMap = Arc<HashMap<String, Arc<dyn Adapter>>>;

fn load_adapters(path: &std::path::Path) -> AdapterMap {
    let mut map: HashMap<String, Arc<dyn Adapter>> = HashMap::new();
    if !path.exists() {
        return Arc::new(map);
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            warn!(path = %path.display(), error = %e, "no se pudo leer devices config");
            return Arc::new(map);
        }
    };
    let cfg: DevicesFile = match serde_json::from_str(&text) {
        Ok(c) => c,
        Err(e) => {
            warn!(path = %path.display(), error = %e, "devices config inválido");
            return Arc::new(map);
        }
    };
    for d in cfg.devices {
        let interval = Duration::from_secs(d.poll_interval_secs.unwrap_or(60).max(1));
        match d.adapter.as_str() {
            "pi30" => {
                let mut a = Pi30Adapter::new(&d.id, &d.address, interval);
                if let Some(b) = d.brand {
                    a.brand = b;
                }
                if let Some(m) = d.model {
                    a.model = m;
                }
                info!(id = %d.id, adapter = "pi30", address = %d.address, "adaptador registrado");
                map.insert(d.id.clone(), Arc::new(a));
            }
            "modbus" => {
                let profile: Result<ModbusProfile, String> = if let Some(p) = d.profile {
                    serde_json::from_value(p).map_err(|e| e.to_string())
                } else if let Some(file) = d.profile_file {
                    std::fs::read_to_string(&file)
                        .map_err(|e| e.to_string())
                        .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
                } else {
                    Err("falta profile o profile_file".to_string())
                };
                match profile {
                    Ok(profile) => {
                        let a = ModbusTcpAdapter::new(&d.id, &d.address, profile, interval);
                        info!(id = %d.id, adapter = "modbus", address = %d.address, "adaptador registrado");
                        map.insert(d.id.clone(), Arc::new(a));
                    }
                    Err(e) => warn!(id = %d.id, error = %e, "perfil Modbus inválido"),
                }
            }
            other => warn!(id = %d.id, adapter = other, "adaptador desconocido"),
        }
    }
    Arc::new(map)
}

/// Registro JSONL de una trama/porción observada.
#[derive(Debug, Serialize)]
struct Record {
    ts: DateTime<Utc>,
    conn: u64,
    peer: String,
    direction: &'static str,
    stream: &'static str,
    len: usize,
    hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

fn hex(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn to_record(ev: &RawEvent, chunk: &ParsedChunk) -> Record {
    let (stream, text) = match chunk.stream {
        StreamKind::At => (
            "at",
            Some(String::from_utf8_lossy(&chunk.payload).into_owned()),
        ),
        StreamKind::Binary => ("binary", None),
    };
    Record {
        ts: ev.ts,
        conn: ev.conn_id,
        peer: ev.peer.to_string(),
        direction: match ev.direction {
            Direction::ClientToServer => "c2s",
            Direction::ServerToClient => "s2c",
        },
        stream,
        len: chunk.payload.len(),
        hex: hex(&chunk.payload),
        text,
    }
}

#[derive(Debug, Default)]
struct ConnDecoder {
    s2c: Vec<u8>,
    c2s: Vec<u8>,
    session: MustSession,
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

/// Procesa bytes del servidor hacia el dongle (preguntas AT + peticiones Modbus).
fn process_s2c(state: &mut ConnDecoder, data: &[u8]) {
    let mut buf = std::mem::take(&mut state.s2c);
    buf.extend_from_slice(data);
    loop {
        if buf.is_empty() {
            break;
        }
        if buf.starts_with(b"AT") {
            if let Some(pos) = find_crlf(&buf) {
                buf.drain(..pos + 2);
                continue;
            }
            break;
        }
        if buf.len() == 1 && buf[0] == b'A' {
            break;
        }
        match try_take_request(&buf) {
            Ok(None) => break,
            Ok(Some((frame, n))) => {
                buf.drain(..n);
                state.session.on_request(&frame);
            }
            Err(e) => {
                warn!(error = %e, "petición Modbus inválida en el stream; resincronizando");
                buf.remove(0);
            }
        }
    }
    state.s2c = buf;
}

/// Procesa bytes del dongle hacia el servidor (respuestas AT + respuestas Modbus)
/// y devuelve las medidas decodificadas listas para escribir.
fn process_c2s(
    state: &mut ConnDecoder,
    data: &[u8],
    ts: DateTime<Utc>,
    device_id: &str,
) -> Vec<Measurement> {
    let mut out = Vec::new();
    let mut buf = std::mem::take(&mut state.c2s);
    buf.extend_from_slice(data);
    loop {
        if buf.is_empty() {
            break;
        }
        if buf.starts_with(b"AT") {
            if let Some(pos) = find_crlf(&buf) {
                buf.drain(..pos + 2);
                continue;
            }
            break;
        }
        if buf.len() == 1 && buf[0] == b'A' {
            break;
        }
        match try_take_response(&buf) {
            Ok(None) => break,
            Ok(Some((frame, n))) => {
                let frame_hex = hex(&buf[..n]);
                buf.drain(..n);
                if let Some(m) = state.session.on_response(&frame, &frame_hex, ts, device_id) {
                    out.push(m);
                }
            }
            Err(e) => {
                warn!(error = %e, "respuesta Modbus inválida en el stream; resincronizando");
                buf.remove(0);
            }
        }
    }
    state.c2s = buf;
    out
}

fn open_log(path: &std::path::Path) -> anyhow::Result<tokio::fs::File> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creando directorio {}", dir.display()))?;
        }
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("abriendo {}", path.display()))?;
    Ok(tokio::fs::File::from_std(file))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();

    let mut raw_writer = Some(open_log(&args.raw_log)?);
    info!(raw_log = %args.raw_log.display(), "log de tramas abierto");
    let mut decoded_writer = open_log(&args.decoded_log)?;
    info!(
        decoded_log = %args.decoded_log.display(),
        device_id = %args.device_id,
        mode = ?args.mode,
        "log de medidas decodificadas abierto"
    );

    let store = Arc::new(Store::open(&args.db)?);
    info!(db = %args.db.display(), "almacén SQLite abierto");

    let adapters = load_adapters(&args.devices_config);
    let alarms = alarms::AlarmEngine::load(&args.alarms_config);
    let automations = automations::AutomationEngine::load(&args.automations_config);

    let (event_tx, _) = broadcast::channel::<Measurement>(256);
    let (measurement_tx, mut measurement_rx) = mpsc::channel::<Measurement>(1024);

    let mut tasks = Vec::new();

    if !args.api_disable {
        let listener = tokio::net::TcpListener::bind(args.api_listen)
            .await
            .with_context(|| format!("escuchando API en {}", args.api_listen))?;
        let state = api::ApiState {
            store: store.clone(),
            token: if args.api_token.is_empty() {
                None
            } else {
                Some(args.api_token.clone())
            },
            events: event_tx.clone(),
            adapters: adapters.clone(),
            alarms: alarms.clone(),
            auth_user: args.auth_user.clone(),
            auth_password: if args.auth_password.is_empty() {
                None
            } else {
                Some(args.auth_password.clone())
            },
            sessions: Arc::new(std::sync::Mutex::new(HashMap::new())),
        };
        let app = api::router(state);
        let login = !args.auth_password.is_empty();
        let token = !args.api_token.is_empty();
        if !login && !token {
            warn!("autenticación deshabilitada: define SOLARHUB_AUTH_PASSWORD o SOLARHUB_API_TOKEN");
        }
        info!(listen = %args.api_listen, login, api_token = token, "API/dashboard escuchando");
        tasks.push(tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                warn!(error = %e, "API terminó");
            }
        }));
    }

    // Persistencia: SQLite + SSE + JSONL + alarmas + automatizaciones.
    let store_persist = store.clone();
    let event_tx_persist = event_tx.clone();
    let alarms_persist = alarms.clone();
    let automations_persist = automations.clone();
    let adapters_persist = adapters.clone();
    let persist = tokio::spawn(async move {
        while let Some(m) = measurement_rx.recv().await {
            if let Err(e) = store_persist.insert_sample(&m) {
                warn!(error = %e, "error guardando muestra en SQLite");
            }
            alarms_persist.on_measurement(&store_persist, &m).await;
            automations_persist
                .on_measurement(&store_persist, &adapters_persist, &m)
                .await;
            let _ = event_tx_persist.send(m.clone());
            match serde_json::to_string(&m) {
                Ok(line) => {
                    if let Err(e) = decoded_writer.write_all(line.as_bytes()).await {
                        warn!(error = %e, "error escribiendo JSONL de medidas");
                    }
                    let _ = decoded_writer.write_all(b"\n").await;
                }
                Err(e) => warn!(error = %e, "error serializando medida"),
            }
            let _ = decoded_writer.flush().await;
        }
    });

    match args.mode {
        Mode::Relay => {
            let mut writer = raw_writer.take().context("raw writer no disponible")?;
            let (tx, mut rx) = mpsc::channel::<RawEvent>(1024);

            {
                let tx = tx.clone();
                let ep = RelayEndpoint {
                    listen: args.primary_listen,
                    upstream: args.primary_upstream.clone(),
                };
                tasks.push(tokio::spawn(async move {
                    if let Err(e) = run_relay(ep, tx).await {
                        warn!(error = %e, "relay primario terminó");
                    }
                }));
            }
            if !args.secondary_disable {
                let tx = tx.clone();
                let ep = RelayEndpoint {
                    listen: args.secondary_listen,
                    upstream: args.secondary_upstream.clone(),
                };
                tasks.push(tokio::spawn(async move {
                    if let Err(e) = run_relay(ep, tx).await {
                        warn!(error = %e, "relay secundario terminó");
                    }
                }));
            }
            drop(tx);

            let device_id = args.device_id.clone();
            let measurements = measurement_tx.clone();
            let mut sniffers: HashMap<(u64, &'static str), EyebondSniffer> = HashMap::new();
            let mut decoders: HashMap<u64, ConnDecoder> = HashMap::new();
            tasks.push(tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    let key = (ev.conn_id, ev.direction.as_str());
                    let sniffer = sniffers.entry(key).or_default();
                    let chunks = sniffer.feed(&ev.data);
                    for chunk in &chunks {
                        let rec = to_record(&ev, chunk);
                        match serde_json::to_string(&rec) {
                            Ok(line) => {
                                if let Err(e) = writer.write_all(line.as_bytes()).await {
                                    warn!(error = %e, "error escribiendo JSONL de tramas");
                                }
                                let _ = writer.write_all(b"\n").await;
                            }
                            Err(e) => warn!(error = %e, "error serializando registro"),
                        }
                    }
                    let _ = writer.flush().await;

                    let state = decoders.entry(ev.conn_id).or_default();
                    let decoded = match ev.direction {
                        Direction::ServerToClient => {
                            process_s2c(state, &ev.data);
                            Vec::new()
                        }
                        Direction::ClientToServer => {
                            process_c2s(state, &ev.data, ev.ts, &device_id)
                        }
                    };
                    for m in decoded {
                        let _ = measurements.send(m).await;
                    }
                }
            }));
        }
        Mode::Local => {
            drop(raw_writer.take());
            let poll = Duration::from_secs(args.poll_interval_secs.max(1));
            let cfg = LocalServerConfig {
                listen: args.primary_listen,
                device_id: args.device_id.clone(),
                poll_interval: poll,
            };
            {
                let emit = measurement_tx.clone();
                tasks.push(tokio::spawn(async move {
                    if let Err(e) = run_local_server(cfg, emit).await {
                        warn!(error = %e, "servidor local primario terminó");
                    }
                }));
            }
            if !args.secondary_disable {
                let cfg2 = LocalServerConfig {
                    listen: args.secondary_listen,
                    device_id: args.device_id.clone(),
                    poll_interval: poll,
                };
                let emit = measurement_tx.clone();
                tasks.push(tokio::spawn(async move {
                    if let Err(e) = run_local_server(cfg2, emit).await {
                        warn!(error = %e, "servidor local secundario terminó");
                    }
                }));
            }
        }
    }
    // Adaptadores adicionales configurados (PI30, Modbus TCP…).
    for (id, adapter) in adapters.iter() {
        let adapter = adapter.clone();
        let emit = measurement_tx.clone();
        let id_log = id.clone();
        tasks.push(tokio::spawn(async move {
            if let Err(e) = adapter.run(emit).await {
                warn!(device = %id_log, error = %e, "adaptador terminó");
            }
        }));
    }

    // Vigilancia de pérdida de datos (cada 30 s).
    {
        let alarms_bg = alarms.clone();
        let store_bg = store.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                alarms_bg.check_data_loss(&store_bg).await;
            }
        }));
    }

    drop(measurement_tx);

    tokio::signal::ctrl_c().await?;
    info!("señal de parada recibida; cerrando");
    for t in tasks {
        t.abort();
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), persist).await;
    Ok(())
}
