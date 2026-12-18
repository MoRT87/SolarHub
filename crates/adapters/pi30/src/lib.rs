//! Protocolo ASCII PI30/PI18 (Axpert/MUST/PowMr y compatibles).
//!
//! Implementa CRC-16/XMODEM con la regla especial de PI30 (los bytes de CRC
//! iguales a `(`, CR o LF se incrementan en 1), codificación de comandos,
//! decodificación de respuestas y parseo de `QPIGS` y `QMOD`.

pub mod protocol;

pub use protocol::{
    build_response, crc16_xmodem, decode_qmod, decode_qpigs, decode_response, encode_command,
    Pi30Error,
};

use async_trait::async_trait;
use chrono::Utc;
use solarhub_core::{Adapter, Capabilities, Measurement};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tracing::{debug, warn};

#[derive(Debug, Clone)]
pub struct Pi30Adapter {
    pub device_id: String,
    pub address: String,
    pub brand: String,
    pub model: String,
    pub poll_interval: Duration,
}

impl Pi30Adapter {
    pub fn new(
        device_id: impl Into<String>,
        address: impl Into<String>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            device_id: device_id.into(),
            address: address.into(),
            brand: "MUST".to_string(),
            model: "PI30".to_string(),
            poll_interval,
        }
    }
}

#[async_trait]
impl Adapter for Pi30Adapter {
    fn name(&self) -> &'static str {
        "pi30"
    }

    fn brands(&self) -> &'static [&'static str] {
        &["MUST", "Axpert", "PowMr", "Mecer", "EASUN"]
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            read: true,
            control: false,
        }
    }

    async fn run(&self, emit: mpsc::Sender<Measurement>) -> anyhow::Result<()> {
        loop {
            match self.poll_once().await {
                Ok(metrics) => {
                    let mut m = Measurement::new(
                        &self.device_id,
                        &self.brand,
                        &self.model,
                        "pi30",
                        "tcp",
                    );
                    m.ts = Utc::now();
                    m.metrics = metrics;
                    if emit.send(m).await.is_err() {
                        return Ok(());
                    }
                }
                Err(e) => warn!(device = %self.device_id, address = %self.address, error = %e, "fallo PI30"),
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }
}

impl Pi30Adapter {
    async fn poll_once(&self) -> anyhow::Result<std::collections::BTreeMap<String, solarhub_core::MetricValue>> {
        let mut stream = tokio::time::timeout(
            Duration::from_secs(5),
            TcpStream::connect(&self.address),
        )
        .await??;
        let _ = stream.set_nodelay(true);

        let qpigs = query_line(&mut stream, "QPIGS", Duration::from_secs(3)).await?;
        let payload = decode_response(&qpigs)?;
        let mut metrics = decode_qpigs(&payload);

        match query_line(&mut stream, "QMOD", Duration::from_secs(3)).await {
            Ok(line) => match decode_response(&line) {
                Ok(payload) => {
                    if let Some(mode) = decode_qmod(&payload) {
                        metrics.insert(
                            "inverter_mode".to_string(),
                            solarhub_core::MetricValue::Text(mode.to_string()),
                        );
                    }
                }
                Err(e) => debug!(error = %e, "respuesta QMOD inválida"),
            },
            Err(e) => debug!(error = %e, "sin respuesta QMOD"),
        }
        Ok(metrics)
    }
}

async fn query_line(stream: &mut TcpStream, command: &str, timeout: Duration) -> anyhow::Result<Vec<u8>> {
    let req = encode_command(command);
    tokio::time::timeout(timeout, stream.write_all(&req)).await??;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 256];
    loop {
        let n = tokio::time::timeout(timeout, stream.read(&mut tmp)).await??;
        if n == 0 {
            anyhow::bail!("conexión PI30 cerrada");
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.iter().position(|&b| b == b'\r') {
            buf.truncate(pos + 1);
            return Ok(buf);
        }
        if buf.len() > 4096 {
            anyhow::bail!("respuesta PI30 demasiado larga");
        }
    }
}
