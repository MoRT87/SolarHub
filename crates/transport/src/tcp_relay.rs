use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// dongle -> (nosotros) -> nube
    ClientToServer,
    /// nube -> (nosotros) -> dongle
    ServerToClient,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::ClientToServer => "c2s",
            Direction::ServerToClient => "s2c",
        }
    }
}

/// Trozo de flujo observado en el relay, tal como llegó del socket.
#[derive(Debug, Clone)]
pub struct RawEvent {
    pub conn_id: u64,
    pub ts: DateTime<Utc>,
    pub peer: SocketAddr,
    pub direction: Direction,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub struct RelayEndpoint {
    pub listen: SocketAddr,
    /// host:port al que se reenvía (se resuelve en cada conexión).
    pub upstream: String,
}

/// Arranca un listener TCP que reenvía cada conexión al upstream indicado y
/// publica una copia de todos los bytes en `events`.
pub async fn run_relay(
    endpoint: RelayEndpoint,
    events: mpsc::Sender<RawEvent>,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(endpoint.listen).await?;
    info!(
        listen = %endpoint.listen,
        upstream = %endpoint.upstream,
        "relay TCP escuchando"
    );
    let next_id = Arc::new(AtomicU64::new(1));
    loop {
        let (client, peer) = listener.accept().await?;
        let upstream = endpoint.upstream.clone();
        let events = events.clone();
        let conn_id = next_id.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            if let Err(e) = handle_conn(conn_id, peer, client, &upstream, events).await {
                warn!(conn_id, %peer, error = %e, "conexión del relay terminada con error");
            } else {
                debug!(conn_id, %peer, "conexión del relay cerrada");
            }
        });
    }
}

async fn handle_conn(
    conn_id: u64,
    peer: SocketAddr,
    client: TcpStream,
    upstream: &str,
    events: mpsc::Sender<RawEvent>,
) -> std::io::Result<()> {
    let upstream_stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(upstream))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout conectando upstream"))??;
    let _ = upstream_stream.set_nodelay(true);
    let _ = client.set_nodelay(true);

    info!(conn_id, %peer, upstream, "conexión relay establecida");

    let (mut cr, mut cw) = client.into_split();
    let (mut ur, mut uw) = upstream_stream.into_split();

    let c2s = pump(
        conn_id,
        peer,
        Direction::ClientToServer,
        &mut cr,
        &mut uw,
        &events,
    );
    let s2c = pump(
        conn_id,
        peer,
        Direction::ServerToClient,
        &mut ur,
        &mut cw,
        &events,
    );

    let (r1, r2) = tokio::join!(c2s, s2c);
    r1?;
    r2?;
    info!(conn_id, %peer, "conexión relay cerrada");
    Ok(())
}

async fn pump<R, W>(
    conn_id: u64,
    peer: SocketAddr,
    direction: Direction,
    reader: &mut R,
    writer: &mut W,
    events: &mpsc::Sender<RawEvent>,
) -> std::io::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; 8192];
    loop {
        let n = match reader.read(&mut buf).await {
            Ok(0) => {
                // EOF: cerrar el sentido de escritura del otro extremo.
                let _ = writer.shutdown().await;
                return Ok(());
            }
            Ok(n) => n,
            Err(e) => {
                let _ = writer.shutdown().await;
                return Err(e);
            }
        };
        let data = Bytes::copy_from_slice(&buf[..n]);
        // Reenviar siempre, aunque el receptor de eventos esté cerrado.
        writer.write_all(&data).await?;
        writer.flush().await?;
        let _ = events
            .send(RawEvent {
                conn_id,
                ts: Utc::now(),
                peer,
                direction,
                data,
            })
            .await;
    }
}
