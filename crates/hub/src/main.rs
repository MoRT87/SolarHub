use anyhow::Context;
use chrono::{DateTime, Utc};
use clap::Parser;
use solarhub_adapter_eybond::{EyebondSniffer, ParsedChunk, StreamKind};
use solarhub_transport::{run_relay, Direction, RawEvent, RelayEndpoint};
use serde::Serialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tracing::{info, warn};

#[derive(Debug, Parser)]
#[command(name = "solarhub", version, about = "Relay EyBond + log de tramas (F1)")]
struct Args {
    /// Fichero JSONL donde se guardan las tramas observadas.
    #[arg(long, env = "SOLARHUB_RAW_LOG", default_value = "data/raw.jsonl")]
    raw_log: PathBuf,

    /// Escucha del puerto primario (el MikroTik redirige aquí 18899).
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();

    if let Some(dir) = args.raw_log.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creando directorio {}", dir.display()))?;
        }
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.raw_log)
        .with_context(|| format!("abriendo {}", args.raw_log.display()))?;
    let mut writer = tokio::fs::File::from_std(file);
    info!(raw_log = %args.raw_log.display(), "log de tramas abierto");

    let (tx, mut rx) = mpsc::channel::<RawEvent>(1024);

    let mut tasks = Vec::new();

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

    // Consumidor: separa AT/binario y escribe JSONL.
    let mut sniffers: HashMap<(u64, &'static str), EyebondSniffer> = HashMap::new();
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
                            warn!(error = %e, "error escribiendo JSONL");
                        }
                        let _ = writer.write_all(b"\n").await;
                    }
                    Err(e) => warn!(error = %e, "error serializando registro"),
                }
            }
            let _ = writer.flush().await;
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
