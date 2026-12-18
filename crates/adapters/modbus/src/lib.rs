//! Adaptador Modbus TCP genérico con perfiles de registros declarativos (JSON).
//!
//! Permite integrar marcas/modelos nuevos sin tocar el núcleo: el perfil define
//! las direcciones, escala, signo y si un registro es escribible (FC06).

use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use solarhub_core::{Adapter, Capabilities, Measurement, MetricValue};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tracing::{debug, warn};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RegKind {
    U16,
    S16,
    U32,
    S32,
}

impl Default for RegKind {
    fn default() -> Self {
        RegKind::U16
    }
}

fn default_count() -> u16 {
    1
}
fn default_scale() -> f64 {
    1.0
}
fn default_function() -> u8 {
    3
}
fn default_slave() -> u8 {
    1
}
fn default_brand() -> String {
    "Genérico".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterSpec {
    pub key: String,
    pub register: u16,
    #[serde(default = "default_function")]
    pub function: u8,
    #[serde(default = "default_count")]
    pub count: u16,
    /// Divisor aplicado al valor crudo (p. ej. 10 para 0,1 V).
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub kind: RegKind,
    #[serde(default)]
    pub writable: bool,
}

impl RegisterSpec {
    fn word_count(&self) -> u16 {
        match self.kind {
            RegKind::U16 | RegKind::S16 => 1,
            RegKind::U32 | RegKind::S32 => 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModbusProfile {
    pub name: String,
    #[serde(default = "default_brand")]
    pub brand: String,
    pub model: String,
    #[serde(default = "default_slave")]
    pub slave: u8,
    pub registers: Vec<RegisterSpec>,
}

#[derive(Debug, Clone)]
pub struct ModbusTcpAdapter {
    pub device_id: String,
    pub address: String,
    pub profile: ModbusProfile,
    pub poll_interval: Duration,
}

impl ModbusTcpAdapter {
    pub fn new(
        device_id: impl Into<String>,
        address: impl Into<String>,
        profile: ModbusProfile,
        poll_interval: Duration,
    ) -> Self {
        Self {
            device_id: device_id.into(),
            address: address.into(),
            profile,
            poll_interval,
        }
    }

    /// Le poll_once de todos los registros definidos en el perfil.
    pub async fn poll_once(&self) -> anyhow::Result<BTreeMap<String, MetricValue>> {
        let mut stream = tokio::time::timeout(
            Duration::from_secs(5),
            TcpStream::connect(&self.address),
        )
        .await??;
        let _ = stream.set_nodelay(true);
        let mut tid = 1u16;
        let mut metrics = BTreeMap::new();
        for spec in &self.profile.registers {
            let count = spec.count.max(spec.word_count());
            let words = read_registers(
                &mut stream,
                &mut tid,
                self.profile.slave,
                spec.function,
                spec.register,
                count,
            )
            .await?;
            if let Some(value) = decode_value(spec, &words) {
                metrics.insert(spec.key.clone(), MetricValue::Number(value));
            }
        }
        Ok(metrics)
    }
}

fn decode_value(spec: &RegisterSpec, words: &[u16]) -> Option<f64> {
    let raw: f64 = match spec.kind {
        RegKind::U16 => f64::from(*words.first()?),
        RegKind::S16 => (*words.first()? as i16) as f64,
        RegKind::U32 => {
            let hi = *words.first()?;
            let lo = *words.get(1)?;
            f64::from((u32::from(hi) << 16) | u32::from(lo))
        }
        RegKind::S32 => {
            let hi = *words.first()?;
            let lo = *words.get(1)?;
            let raw = (u32::from(hi) << 16) | u32::from(lo);
            (raw as i32) as f64
        }
    };
    Some(raw / spec.scale)
}

fn encode_raw(spec: &RegisterSpec, value: f64) -> anyhow::Result<u16> {
    let raw = (value * spec.scale).round();
    match spec.kind {
        RegKind::U16 => {
            if !(0.0..=65535.0).contains(&raw) {
                anyhow::bail!("valor fuera de rango u16: {value}");
            }
            Ok(raw as u16)
        }
        RegKind::S16 => {
            if !(-32768.0..=32767.0).contains(&raw) {
                anyhow::bail!("valor fuera de rango s16: {value}");
            }
            Ok((raw as i16) as u16)
        }
        _ => anyhow::bail!("escritura solo soportada en registros u16/s16"),
    }
}

async fn read_registers(
    stream: &mut TcpStream,
    tid: &mut u16,
    slave: u8,
    function: u8,
    register: u16,
    count: u16,
) -> anyhow::Result<Vec<u16>> {
    let this_tid = *tid;
    *tid = tid.wrapping_add(1);
    let mut req = Vec::with_capacity(12);
    req.extend_from_slice(&this_tid.to_be_bytes());
    req.extend_from_slice(&0u16.to_be_bytes()); // protocolo Modbus
    req.extend_from_slice(&6u16.to_be_bytes()); // unit + PDU (5)
    req.push(slave);
    req.push(function);
    req.extend_from_slice(&register.to_be_bytes());
    req.extend_from_slice(&count.to_be_bytes());
    tokio::time::timeout(Duration::from_secs(3), stream.write_all(&req)).await??;

    let mut header = [0u8; 7];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut header)).await??;
    let resp_tid = u16::from_be_bytes([header[0], header[1]]);
    if resp_tid != this_tid {
        anyhow::bail!("transaction id Modbus no coincide: {resp_tid} != {this_tid}");
    }
    let len = u16::from_be_bytes([header[4], header[5]]) as usize;
    if len < 2 || len > 512 {
        anyhow::bail!("longitud MBAP inválida: {len}");
    }
    let mut pdu = vec![0u8; len - 1];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut pdu)).await??;
    if pdu[0] & 0x80 != 0 {
        anyhow::bail!("excepción Modbus: código {}", pdu.get(1).copied().unwrap_or(0));
    }
    if pdu[0] != function {
        anyhow::bail!("función Modbus inesperada: {}", pdu[0]);
    }
    let byte_count = usize::from(*pdu.get(1).ok_or_else(|| anyhow::anyhow!("PDU corta"))?);
    let data = &pdu[2..];
    if data.len() < byte_count || byte_count != usize::from(count) * 2 {
        anyhow::bail!("byte_count Modbus inesperado: {byte_count}");
    }
    let mut words = Vec::with_capacity(count as usize);
    for chunk in data[..byte_count].chunks_exact(2) {
        words.push(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    Ok(words)
}

async fn write_single_register(
    stream: &mut TcpStream,
    tid: &mut u16,
    slave: u8,
    register: u16,
    raw: u16,
) -> anyhow::Result<()> {
    let this_tid = *tid;
    *tid = tid.wrapping_add(1);
    let mut req = Vec::with_capacity(12);
    req.extend_from_slice(&this_tid.to_be_bytes());
    req.extend_from_slice(&0u16.to_be_bytes());
    req.extend_from_slice(&6u16.to_be_bytes());
    req.push(slave);
    req.push(0x06);
    req.extend_from_slice(&register.to_be_bytes());
    req.extend_from_slice(&raw.to_be_bytes());
    tokio::time::timeout(Duration::from_secs(3), stream.write_all(&req)).await??;
    let mut header = [0u8; 7];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut header)).await??;
    let len = u16::from_be_bytes([header[4], header[5]]) as usize;
    if len < 2 || len > 16 {
        anyhow::bail!("longitud MBAP inválida");
    }
    let mut pdu = vec![0u8; len - 1];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut pdu)).await??;
    if pdu[0] & 0x80 != 0 {
        anyhow::bail!("excepción Modbus al escribir: {}", pdu.get(1).copied().unwrap_or(0));
    }
    Ok(())
}

#[async_trait]
impl Adapter for ModbusTcpAdapter {
    fn name(&self) -> &'static str {
        "modbus"
    }

    fn brands(&self) -> &'static [&'static str] {
        &["Deye", "Growatt", "Solis", "Victron", "Genérico"]
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            read: true,
            control: self.profile.registers.iter().any(|r| r.writable),
        }
    }

    async fn run(&self, emit: mpsc::Sender<Measurement>) -> anyhow::Result<()> {
        loop {
            match self.poll_once().await {
                Ok(metrics) => {
                    let mut m = Measurement::new(
                        &self.device_id,
                        &self.profile.brand,
                        &self.profile.model,
                        "modbus",
                        "tcp",
                    );
                    m.ts = Utc::now();
                    m.metrics = metrics;
                    if emit.send(m).await.is_err() {
                        return Ok(());
                    }
                }
                Err(e) => {
                    warn!(device = %self.device_id, address = %self.address, error = %e, "fallo Modbus TCP")
                }
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }

    async fn write(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let spec = self
            .profile
            .registers
            .iter()
            .find(|r| r.key == key && r.writable)
            .ok_or_else(|| anyhow::anyhow!("registro escribible desconocido: {key}"))?;
        let value: f64 = value.trim().parse()?;
        let raw = encode_raw(spec, value)?;
        let mut stream = tokio::time::timeout(
            Duration::from_secs(5),
            TcpStream::connect(&self.address),
        )
        .await??;
        let mut tid = 1u16;
        write_single_register(
            &mut stream,
            &mut tid,
            self.profile.slave,
            spec.register,
            raw,
        )
        .await?;
        debug!(device = %self.device_id, key, value, raw, "registro Modbus escrito");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> ModbusProfile {
        serde_json::from_str(
            r#"{
              "name": "test",
              "brand": "Deye",
              "model": "Test",
              "slave": 1,
              "registers": [
                {"key": "battery_voltage_v", "register": 183, "scale": 100},
                {"key": "battery_soc_pct", "register": 184},
                {"key": "load_power_w", "register": 178, "writable": true}
              ]
            }"#,
        )
        .unwrap()
    }

    async fn mock_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            loop {
                let mut header = [0u8; 7];
                if sock.read_exact(&mut header).await.is_err() {
                    break;
                }
                let len = u16::from_be_bytes([header[4], header[5]]) as usize;
                let mut pdu = vec![0u8; len - 1];
                if sock.read_exact(&mut pdu).await.is_err() {
                    break;
                }
                let tid = u16::from_be_bytes([header[0], header[1]]);
                let slave = header[6];
                let fc = pdu[0];
                let reg = u16::from_be_bytes([pdu[1], pdu[2]]);
                let value: u16 = match reg {
                    183 => 5190,
                    184 => 80,
                    178 => 750,
                    _ => 0,
                };
                let mut resp = Vec::new();
                resp.extend_from_slice(&tid.to_be_bytes());
                resp.extend_from_slice(&0u16.to_be_bytes());
                if fc == 0x06 {
                    let val = u16::from_be_bytes([pdu[3], pdu[4]]);
                    resp.extend_from_slice(&6u16.to_be_bytes());
                    resp.push(slave);
                    resp.push(0x06);
                    resp.extend_from_slice(&reg.to_be_bytes());
                    resp.extend_from_slice(&val.to_be_bytes());
                } else {
                    resp.extend_from_slice(&5u16.to_be_bytes());
                    resp.push(slave);
                    resp.push(fc);
                    resp.push(2);
                    resp.extend_from_slice(&value.to_be_bytes());
                }
                if sock.write_all(&resp).await.is_err() {
                    break;
                }
            }
        });
        (addr.to_string(), handle)
    }

    #[tokio::test]
    async fn lee_y_escribe_registros() {
        let (addr, server) = mock_server().await;
        let adapter = ModbusTcpAdapter::new("deye-01", addr, profile(), Duration::from_secs(60));
        let metrics = adapter.poll_once().await.unwrap();
        assert_eq!(metrics.get("battery_voltage_v"), Some(&MetricValue::Number(51.9)));
        assert_eq!(metrics.get("battery_soc_pct"), Some(&MetricValue::Number(80.0)));
        assert_eq!(metrics.get("load_power_w"), Some(&MetricValue::Number(750.0)));
        // La siguiente operación abre otra conexión pero el mock acepta solo una;
        // basta con comprobar la lectura y la codificación de write.
        let spec = &adapter.profile.registers[2];
        assert_eq!(encode_raw(spec, 1234.0).unwrap(), 1234);
        server.abort();
    }

    #[tokio::test]
    async fn escribe_registro_fc06() {
        let (addr, server) = mock_server().await;
        let adapter = ModbusTcpAdapter::new("deye-01", addr, profile(), Duration::from_secs(60));
        adapter.write("load_power_w", "1234").await.unwrap();
        server.abort();
    }
}
