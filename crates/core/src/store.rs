//! Almacén SQLite (WAL) para medidas normalizadas y marcos crudos.

use crate::model::{Measurement, MetricValue, RawInfo};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub brand: String,
    pub model: String,
    pub adapter: String,
    pub transport: String,
    pub created_at: String,
    pub updated_at: String,
    pub last_seen: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub id: i64,
    pub ts: String,
    pub device_id: String,
    pub rule: String,
    pub severity: String,
    pub message: String,
    pub state: String,
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creando directorio {}", dir.display()))?;
            }
        }
        let conn = Connection::open(path)
            .with_context(|| format!("abriendo SQLite {}", path.display()))?;
        let mut conn = conn;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS devices (
              id TEXT PRIMARY KEY,
              brand TEXT NOT NULL,
              model TEXT NOT NULL,
              adapter TEXT NOT NULL,
              transport TEXT NOT NULL,
              meta_json TEXT,
              created_at TEXT NOT NULL,
              updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS raw_frames (
              id INTEGER PRIMARY KEY,
              device_id TEXT,
              ts TEXT NOT NULL,
              direction TEXT,
              stream TEXT,
              decoder TEXT,
              hex TEXT NOT NULL,
              length INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS samples (
              id INTEGER PRIMARY KEY,
              device_id TEXT NOT NULL,
              ts TEXT NOT NULL,
              quality TEXT,
              source TEXT,
              metrics_json TEXT NOT NULL,
              raw_frame_id INTEGER
            );

            CREATE INDEX IF NOT EXISTS ix_samples_dev_ts
              ON samples(device_id, ts);
            CREATE INDEX IF NOT EXISTS ix_raw_frames_dev_ts
              ON raw_frames(device_id, ts);

            CREATE TABLE IF NOT EXISTS alarm_events (
              id INTEGER PRIMARY KEY,
              ts TEXT NOT NULL,
              device_id TEXT NOT NULL,
              rule TEXT NOT NULL,
              severity TEXT NOT NULL,
              message TEXT NOT NULL,
              state TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS ix_alarm_events_ts
              ON alarm_events(ts);
            "#,
        )
        .context("inicializando esquema SQLite")?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Guarda un `Measurement` (y su trama cruda si existe) y devuelve el id
    /// de la muestra.
    pub fn insert_sample(&self, m: &Measurement) -> Result<i64> {
        let mut conn = self.conn.lock().expect("mutex SQLite envenenado");
        let tx = conn.transaction()?;
        let ts = m.ts.to_rfc3339();
        let now = Utc::now().to_rfc3339();

        tx.execute(
            r#"
            INSERT INTO devices (id, brand, model, adapter, transport, meta_json, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7)
            ON CONFLICT(id) DO UPDATE SET
              brand = excluded.brand,
              model = excluded.model,
              adapter = excluded.adapter,
              transport = excluded.transport,
              updated_at = excluded.updated_at
            "#,
            params![m.device_id, m.brand, m.model, m.adapter, m.source, now, now],
        )?;

        let raw_frame_id = if let Some(raw) = &m.raw {
            tx.execute(
                r#"
                INSERT INTO raw_frames (device_id, ts, direction, stream, decoder, hex, length)
                VALUES (?1, ?2, 'c2s', 'binary', ?3, ?4, ?5)
                "#,
                params![
                    m.device_id,
                    ts,
                    raw.decoder,
                    raw.frame_hex,
                    raw.frame_hex.len() / 2
                ],
            )?;
            Some(tx.last_insert_rowid())
        } else {
            None
        };

        let metrics_json = serde_json::to_string(&m.metrics)?;
        tx.execute(
            r#"
            INSERT INTO samples (device_id, ts, quality, source, metrics_json, raw_frame_id)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![
                m.device_id,
                ts,
                m.quality,
                m.source,
                metrics_json,
                raw_frame_id
            ],
        )?;
        let sample_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(sample_id)
    }

    /// Registra un evento de alarma/automatización.
    pub fn insert_event(
        &self,
        device_id: &str,
        rule: &str,
        severity: &str,
        message: &str,
        state: &str,
    ) -> Result<i64> {
        let conn = self.conn.lock().expect("mutex SQLite envenenado");
        conn.execute(
            "INSERT INTO alarm_events (ts, device_id, rule, severity, message, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                Utc::now().to_rfc3339(),
                device_id,
                rule,
                severity,
                message,
                state
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_events(&self, limit: usize) -> Result<Vec<EventRecord>> {
        let conn = self.conn.lock().expect("mutex SQLite envenenado");
        let mut stmt = conn.prepare(
            "SELECT id, ts, device_id, rule, severity, message, state
             FROM alarm_events ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 1000) as i64], |r| {
            Ok(EventRecord {
                id: r.get(0)?,
                ts: r.get(1)?,
                device_id: r.get(2)?,
                rule: r.get(3)?,
                severity: r.get(4)?,
                message: r.get(5)?,
                state: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_devices(&self) -> Result<Vec<DeviceInfo>> {
        let conn = self.conn.lock().expect("mutex SQLite envenenado");
        let mut stmt = conn.prepare(
            r#"
            SELECT d.id, d.brand, d.model, d.adapter, d.transport,
                   d.created_at, d.updated_at,
                   (SELECT MAX(s.ts) FROM samples s WHERE s.device_id = d.id) AS last_seen
            FROM devices d
            ORDER BY d.id
            "#,
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(DeviceInfo {
                id: r.get(0)?,
                brand: r.get(1)?,
                model: r.get(2)?,
                adapter: r.get(3)?,
                transport: r.get(4)?,
                created_at: r.get(5)?,
                updated_at: r.get(6)?,
                last_seen: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn latest(&self, device_id: &str) -> Result<Option<Measurement>> {
        let conn = self.conn.lock().expect("mutex SQLite envenenado");
        let mut stmt = conn.prepare(&format!(
            "{} WHERE s.device_id = ?1 ORDER BY s.ts DESC, s.id DESC LIMIT 1",
            SAMPLE_SELECT
        ))?;
        let row = stmt
            .query_row(params![device_id], row_to_measurement)
            .optional()?;
        Ok(row)
    }

    pub fn series(
        &self,
        device_id: &str,
        from: Option<&str>,
        to: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<Measurement>> {
        let conn = self.conn.lock().expect("mutex SQLite envenenado");
        let mut sql = format!("{} WHERE s.device_id = ?1", SAMPLE_SELECT);
        let mut values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(device_id.to_string())];
        if let Some(from) = from {
            sql.push_str(" AND s.ts >= ?");
            values.push(rusqlite::types::Value::Text(from.to_string()));
        }
        if let Some(to) = to {
            sql.push_str(" AND s.ts <= ?");
            values.push(rusqlite::types::Value::Text(to.to_string()));
        }
        sql.push_str(" ORDER BY s.ts DESC, s.id DESC LIMIT ?");
        values.push(rusqlite::types::Value::Integer(
            limit.unwrap_or(1000).clamp(1, 10_000) as i64,
        ));

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), row_to_measurement)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        // Devolver en orden cronológico ascendente para las gráficas.
        out.reverse();
        Ok(out)
    }
}

const SCHEMA_VERSION: i64 = 2;

/// Migraciones de datos/predicados almacenados entre versiones.
fn migrate(conn: &mut Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    let tx = conn.transaction()?;
    if version < 2 {
        // Hasta la v1 el decodificador MUST guardaba grid_power_w con el signo
        // del fabricante (negativo = importación). Normalizamos lo ya guardado
        // a positivo = importación / negativo = exportación.
        let rows = {
            let mut stmt = tx.prepare("SELECT id, metrics_json FROM samples")?;
            let mapped = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut out = Vec::new();
            for row in mapped {
                out.push(row?);
            }
            out
        };
        for (id, json) in rows {
            if let Ok(mut metrics) =
                serde_json::from_str::<BTreeMap<String, MetricValue>>(&json)
            {
                if let Some(MetricValue::Number(v)) = metrics.get_mut("grid_power_w") {
                    *v = -*v;
                    let new_json = serde_json::to_string(&metrics)?;
                    tx.execute(
                        "UPDATE samples SET metrics_json = ?1 WHERE id = ?2",
                        params![new_json, id],
                    )?;
                }
            }
        }
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

const SAMPLE_SELECT: &str = r#"
    SELECT s.ts, s.device_id, d.brand, d.model, d.adapter, s.source, s.quality,
           s.metrics_json, r.decoder, r.hex
    FROM samples s
    JOIN devices d ON d.id = s.device_id
    LEFT JOIN raw_frames r ON r.id = s.raw_frame_id
"#;

fn row_to_measurement(row: &Row<'_>) -> rusqlite::Result<Measurement> {
    let ts: String = row.get(0)?;
    let device_id: String = row.get(1)?;
    let brand: String = row.get(2)?;
    let model: String = row.get(3)?;
    let adapter: String = row.get(4)?;
    let source: Option<String> = row.get(5)?;
    let quality: Option<String> = row.get(6)?;
    let metrics_json: String = row.get(7)?;
    let decoder: Option<String> = row.get(8)?;
    let hex: Option<String> = row.get(9)?;

    let metrics: BTreeMap<String, MetricValue> =
        serde_json::from_str(&metrics_json).unwrap_or_default();
    let ts = DateTime::parse_from_rfc3339(&ts)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());

    Ok(Measurement {
        ts,
        device_id,
        brand,
        model,
        adapter,
        source: source.unwrap_or_else(|| "relay".to_string()),
        quality: quality.unwrap_or_else(|| "ok".to_string()),
        metrics,
        raw: match (decoder, hex) {
            (Some(decoder), Some(hex)) => Some(RawInfo { decoder, frame_hex: hex }),
            _ => None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_db(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "solarhub-test-{name}-{}.db",
            std::process::id()
        ))
    }

    #[test]
    fn guarda_y_consulta_muestras() {
        let path = tmp_db("samples");
        let _ = std::fs::remove_file(&path);
        let store = Store::open(&path).unwrap();

        let mut m = Measurement::new("inverter-01", "MUST", "PV3900", "eybond", "relay")
            .with_metric("battery_voltage_v", 51.9);
        m.raw = Some(RawInfo {
            decoder: "must-pv-ph18-v1".into(),
            frame_hex: "040302ffff75f4".into(),
        });
        store.insert_sample(&m).unwrap();

        let mut m2 = m.clone();
        m2.ts = Utc::now();
        m2.metrics
            .insert("battery_voltage_v".into(), MetricValue::Number(52.1));
        store.insert_sample(&m2).unwrap();

        let devices = store.list_devices().unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].model, "PV3900");
        assert!(devices[0].last_seen.is_some());

        let latest = store.latest("inverter-01").unwrap().unwrap();
        assert_eq!(latest.metrics.get("battery_voltage_v"), Some(&MetricValue::Number(52.1)));
        assert_eq!(latest.raw.as_ref().unwrap().decoder, "must-pv-ph18-v1");

        let series = store.series("inverter-01", None, None, Some(10)).unwrap();
        assert_eq!(series.len(), 2);
        assert!(series[0].ts <= series[1].ts);
        assert!(store.latest("no-existe").unwrap().is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn migra_signo_antiguo_de_potencia_red() {
        let path = tmp_db("migrate");
        let _ = std::fs::remove_file(&path);
        {
            let store = Store::open(&path).unwrap();
            let mut m = Measurement::new("inv-1", "MUST", "PV3900", "eybond", "relay");
            m.metrics
                .insert("grid_power_w".into(), MetricValue::Number(-1252.0));
            store.insert_sample(&m).unwrap();
        }
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        }
        let store = Store::open(&path).unwrap();
        let latest = store.latest("inv-1").unwrap().unwrap();
        assert_eq!(
            latest.metrics.get("grid_power_w"),
            Some(&MetricValue::Number(1252.0))
        );
        let _ = std::fs::remove_file(&path);
    }
}
