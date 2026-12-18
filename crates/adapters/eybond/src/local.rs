//! Servidor EyBond local puro (F4): el hub hace de "nube" y sondea al
//! inversor a través del dongle, sin conexión a internet.

use crate::modbus::{build_read_request, parse_frame, try_take_response};
use crate::must::MustSession;
use chrono::{DateTime, Utc};
use solarhub_core::Measurement;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

/// Bloques Modbus que consulta la nube EyBond (inicio, número de registros).
pub const POLL_BLOCKS: &[(u16, u16)] = &[
    (20001, 16),
    (25201, 74),
    (15201, 21),
    (10101, 12),
    (20101, 32),
    (20142, 2),
    (20213, 2),
    (16205, 4),
    (109, 5),
];

const SLAVE: u8 = 4;
const HB_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct LocalServerConfig {
    pub listen: SocketAddr,
    pub device_id: String,
    pub poll_interval: Duration,
}

/// Arranca un listener que atiende al dongle como si fuera el servidor EyBond.
pub async fn run_local_server(
    cfg: LocalServerConfig,
    emit: mpsc::Sender<Measurement>,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(cfg.listen).await?;
    info!(listen = %cfg.listen, "servidor EyBond local escuchando");
    loop {
        let (stream, peer) = listener.accept().await?;
        let emit = emit.clone();
        let cfg = cfg.clone();
        tokio::spawn(async move {
            info!(%peer, "dongle conectado al servidor local");
            if let Err(e) = handle_dongle(stream, &cfg, emit).await {
                warn!(%peer, error = %e, "conexión local terminada con error");
            } else {
                info!(%peer, "conexión local cerrada");
            }
        });
    }
}

struct Conn {
    rd: tokio::net::tcp::OwnedReadHalf,
    wr: tokio::net::tcp::OwnedWriteHalf,
    buf: Vec<u8>,
}

impl Conn {
    fn new(stream: TcpStream) -> Self {
        let (rd, wr) = stream.into_split();
        Self {
            rd,
            wr,
            buf: Vec::with_capacity(512),
        }
    }

    async fn write_bytes(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.wr.write_all(data).await
    }

    async fn read_more(&mut self, timeout: Duration) -> std::io::Result<usize> {
        let mut tmp = [0u8; 1024];
        let n = tokio::time::timeout(timeout, self.rd.read(&mut tmp))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout leyendo del dongle"))??;
        if n > 0 {
            self.buf.extend_from_slice(&tmp[..n]);
        }
        Ok(n)
    }

    /// Lee una línea AT terminada en `\r\n`.
    async fn read_at_line(&mut self, timeout: Duration) -> std::io::Result<String> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(pos) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let line: Vec<u8> = self.buf.drain(..pos + 2).collect();
                return Ok(String::from_utf8_lossy(&line).trim_end().to_string());
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timeout esperando línea AT",
                ));
            }
            if self.read_more(remaining).await? == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "dongle cerró la conexión",
                ));
            }
        }
    }

    async fn at_query(&mut self, command: &str) -> std::io::Result<String> {
        let mut out = command.as_bytes().to_vec();
        out.extend_from_slice(b"\r\n");
        self.write_bytes(&out).await?;
        // La respuesta esperada empieza por el mismo prefijo sin '?'.
        let prefix = command.split('?').next().unwrap_or(command).to_string();
        for _ in 0..8 {
            let line = self.read_at_line(Duration::from_secs(2)).await?;
            if line.starts_with(&prefix) || line.is_empty() {
                return Ok(line);
            }
            debug!(line = %line, "línea AT inesperada del dongle");
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "sin respuesta AT válida",
        ))
    }

    /// Envía una lectura Modbus RTU y espera la respuesta completa.
    async fn modbus_read(&mut self, start: u16, count: u16, timeout: Duration) -> std::io::Result<Vec<u8>> {
        let req = build_read_request(SLAVE, 3, start, count);
        self.write_bytes(&req).await?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            // Saltar líneas AT que pudieran colarse.
            if self.buf.starts_with(b"AT") {
                if let Some(pos) = self.buf.windows(2).position(|w| w == b"\r\n") {
                    self.buf.drain(..pos + 2);
                    continue;
                }
            } else {
                match try_take_response(&self.buf) {
                    Ok(Some((_frame, n))) => {
                        let frame = self.buf[..n].to_vec();
                        self.buf.drain(..n);
                        return Ok(frame);
                    }
                    Ok(None) => {}
                    Err(e) => {
                        // Resincronizar descartando un byte.
                        debug!(error = %e, "respuesta Modbus inválida; resincronizando");
                        if !self.buf.is_empty() {
                            self.buf.remove(0);
                        }
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "timeout esperando respuesta Modbus",
                ));
            }
            if self.read_more(remaining).await? == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "dongle cerró la conexión",
                ));
            }
        }
    }
}

async fn handshake(conn: &mut Conn) {
    let syst = format!("AT+SYST={}", Utc::now().format("%Y%m%d%H%M%S"));
    let commands = [
        "AT+DTUPN?",
        "AT+ATVER?",
        "AT+FWVER?",
        "AT+WFSS?",
        "AT+BTSSS?",
        "AT+CLDSRVHOST1?",
        "AT+UART?",
        "AT+ENUPMODE?",
        &syst,
    ];
    for cmd in commands {
        match conn.at_query(cmd).await {
            Ok(line) => debug!(cmd, response = %line, "handshake AT"),
            Err(e) => debug!(cmd, error = %e, "sin respuesta a comando AT"),
        }
    }
}

async fn handle_dongle(
    stream: TcpStream,
    cfg: &LocalServerConfig,
    emit: mpsc::Sender<Measurement>,
) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    let mut conn = Conn::new(stream);
    handshake(&mut conn).await;

    let mut session = MustSession::new();
    let mut last_hb: Option<tokio::time::Instant> = None;

    loop {
        let cycle_start = tokio::time::Instant::now();
        for &(start, count) in POLL_BLOCKS {
            let req = build_read_request(SLAVE, 3, start, count);
            if let Ok(frame) = parse_frame(&req) {
                session.on_request(&frame);
            }
            match conn.modbus_read(start, count, Duration::from_secs(3)).await {
                Ok(bytes) => {
                    let hex = hex(&bytes);
                    match parse_frame(&bytes) {
                        Ok(frame) => {
                            let ts: DateTime<Utc> = Utc::now();
                            if let Some(m) =
                                session.on_response(&frame, &hex, ts, &cfg.device_id)
                            {
                                if emit.send(m).await.is_err() {
                                    return Ok(());
                                }
                            }
                        }
                        Err(e) => warn!(start, error = %e, "respuesta Modbus local inválida"),
                    }
                }
                Err(e) => {
                    warn!(start, count, error = %e, "fallo en lectura Modbus local");
                    return Err(e);
                }
            }
        }

        // Heartbeat y espera hasta el siguiente ciclo, manteniendo viva la sesión.
        loop {
            let now = tokio::time::Instant::now();
            let next_poll = cycle_start + cfg.poll_interval;
            let hb_due = last_hb
                .map(|t| now.duration_since(t) >= HB_INTERVAL)
                .unwrap_or(true);
            if hb_due && now < next_poll {
                match conn.at_query("AT+HTBT?").await {
                    Ok(_) => last_hb = Some(tokio::time::Instant::now()),
                    Err(e) => {
                        debug!(error = %e, "heartbeat fallido");
                        return Err(e);
                    }
                }
                continue;
            }
            if now >= next_poll {
                break;
            }
            let wait = (next_poll - now).min(Duration::from_secs(1));
            tokio::time::sleep(wait).await;
        }
    }
}

fn hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        let _ = write!(s, "{b:02x}");
    }
    s
}
