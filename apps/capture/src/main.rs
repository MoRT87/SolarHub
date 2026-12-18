//! Utilidad F0/F1: escucha en un puerto TCP y vuelca lo recibido a JSONL
//! (clasificando líneas AT y bloques binarios con el sniffer de EyBond).

use anyhow::Context;
use chrono::{DateTime, Utc};
use clap::Parser;
use solarhub_adapter_eybond::{EyebondSniffer, ParsedChunk, StreamKind};
use serde::Serialize;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tracing::{info, warn};

#[derive(Debug, Parser)]
#[command(name = "capture", version, about = "Capturador TCP a JSONL")]
struct Args {
    /// Dirección de escucha.
    #[arg(long, default_value = "0.0.0.0:18899")]
    listen: SocketAddr,
    /// Fichero JSONL de salida.
    #[arg(long, default_value = "captures/eybond.jsonl")]
    out: PathBuf,
}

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
    use std::fmt::Write;
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn to_record(conn: u64, peer: SocketAddr, chunk: &ParsedChunk) -> Record {
    let (stream, text) = match chunk.stream {
        StreamKind::At => (
            "at",
            Some(String::from_utf8_lossy(&chunk.payload).into_owned()),
        ),
        StreamKind::Binary => ("binary", None),
    };
    Record {
        ts: Utc::now(),
        conn,
        peer: peer.to_string(),
        direction: "c2s",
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
    if let Some(dir) = args.out.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.out)
        .with_context(|| format!("abriendo {}", args.out.display()))?;
    let mut writer = tokio::fs::File::from_std(file);

    let (tx, mut rx) = mpsc::channel::<Record>(1024);
    let _writer_task = tokio::spawn(async move {
        while let Some(rec) = rx.recv().await {
            if let Ok(line) = serde_json::to_string(&rec) {
                let _ = writer.write_all(line.as_bytes()).await;
                let _ = writer.write_all(b"\n").await;
                let _ = writer.flush().await;
            }
        }
    });

    let listener = TcpListener::bind(args.listen).await?;
    info!(listen = %args.listen, out = %args.out.display(), "capturador escuchando");
    let next_id = Arc::new(AtomicU64::new(1));

    loop {
        let (mut sock, peer) = listener.accept().await?;
        let tx = tx.clone();
        let conn = next_id.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            info!(conn, %peer, "conexión aceptada");
            let mut sniffer = EyebondSniffer::new();
            let mut buf = vec![0u8; 8192];
            loop {
                match sock.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        for chunk in sniffer.feed(&buf[..n]) {
                            let _ = tx.send(to_record(conn, peer, &chunk)).await;
                        }
                    }
                    Err(e) => {
                        warn!(conn, %peer, error = %e, "error de lectura");
                        break;
                    }
                }
            }
            if let Some(chunk) = sniffer.flush() {
                let _ = tx.send(to_record(conn, peer, &chunk)).await;
            }
            info!(conn, %peer, "conexión cerrada");
        });
    }
}
