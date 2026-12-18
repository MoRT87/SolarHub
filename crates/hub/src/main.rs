use anyhow::Context;
use chrono::{DateTime, Utc};
use clap::Parser;
use solarhub_adapter_eybond::{
    try_take_request, try_take_response, EyebondSniffer, MustSession, ParsedChunk, StreamKind,
};
use solarhub_core::{Measurement, Store};
use solarhub_transport::{run_relay, Direction, RawEvent, RelayEndpoint};
use serde::Serialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};

mod api;

#[derive(Debug, Parser)]
#[command(
    name = "solarhub",
    version,
    about = "Relay EyBond + decodificación MUST PV/PH18"
)]
struct Args {
    /// Fichero JSONL donde se guardan las tramas observadas.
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
    /// Desactiva la API REST/dashboard.
    #[arg(long, env = "SOLARHUB_API_DISABLE", default_value_t = false)]
    api_disable: bool,

    /// Escucha del puerto primario (el router redirige aquí 18899).
    #[arg(long, env = "SOLARHUB_PRIMARY_LISTEN", default_value = "0.0.0.0:18899")]
    primary_listen: SocketAddr,
    /// Upstream real del puerto primario.
    #[arg(long, env = "SOLARHUB_PRIMARY_UPSTREAM", default_value = "iot.eybond.com:18899")]
    primary_upstream: String,

    /// Escucha del puerto secundario (38899).
    #[arg(long, env = "SOLARHUB_SECONDARY_LISTEN", default_value = "0.0.0.0:38899")]
    secondary_listen: SocketAddr,
    /// Upstream real del puerto secundario.
    #[arg(long, env = "SOLARHUB_SECONDARY_UPSTREAM", default_value = "iot3.eybond.com:38899")]
    secondary_upstream: String,

    /// Desactiva el segundo listener.
    #[arg(long, env = "SOLARHUB_SECONDARY_DISABLE", default_value_t = false)]
    secondary_disable: bool,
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
) -> Vec<solarhub_core::Measurement> {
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

    let mut writer = open_log(&args.raw_log)?;
    info!(raw_log = %args.raw_log.display(), "log de tramas abierto");

    let mut decoded_writer = open_log(&args.decoded_log)?;
    info!(
        decoded_log = %args.decoded_log.display(),
        device_id = %args.device_id,
        "log de medidas decodificadas abierto"
    );

    let store = Arc::new(Store::open(&args.db)?);
    info!(db = %args.db.display(), "almacén SQLite abierto");

    let (event_tx, _) = broadcast::channel::<Measurement>(256);

    let (tx, mut rx) = mpsc::channel::<RawEvent>(1024);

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
        };
        let app = api::router(state);
        info!(listen = %args.api_listen, auth = !args.api_token.is_empty(), "API/dashboard escuchando");
        tasks.push(tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                warn!(error = %e, "API terminó");
            }
        }));
    }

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
    let store_consumer = store.clone();
    // Consumidor: guarda crudos, decodifica Modbus MUST y persiste en SQLite.
    let mut sniffers: HashMap<(u64, &'static str), EyebondSniffer> = HashMap::new();
    let mut decoders: HashMap<u64, ConnDecoder> = HashMap::new();
    let consumer = tokio::spawn(async move {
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
            let measurements = match ev.direction {
                Direction::ServerToClient => {
                    process_s2c(state, &ev.data);
                    Vec::new()
                }
                Direction::ClientToServer => process_c2s(state, &ev.data, ev.ts, &device_id),
            };
            for m in measurements {
                if let Err(e) = store_consumer.insert_sample(&m) {
                    warn!(error = %e, "error guardando muestra en SQLite");
                }
                let _ = event_tx.send(m.clone());
                match serde_json::to_string(&m) {
                    Ok(line) => {
                        if let Err(e) = decoded_writer.write_all(line.as_bytes()).await {
                            warn!(error = %e, "error escribiendo JSONL de medidas");
                        }
                        let _ = decoded_writer.write_all(b"\n").await;
                    }
                    Err(e) => warn!(error = %e, "error serializando medida"),
                }
            }
            let _ = decoded_writer.flush().await;
        }
    });

    tokio::signal::ctrl_c().await?;
    info!("señal de parada recibida; cerrando");
    for t in tasks {
        t.abort();
    }
    let _ = consumer.await;
    Ok(())
}
