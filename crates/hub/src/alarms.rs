//! Motor de alarmas: reglas de umbral sobre métricas, pérdida de datos y
//! notificación opcional por webhook HTTP.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use solarhub_core::{Measurement, MetricValue, Store};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tracing::{info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CmpOp {
    Gt,
    Ge,
    Lt,
    Le,
    Eq,
    Ne,
}

impl CmpOp {
    pub fn matches(self, value: f64, threshold: f64) -> bool {
        match self {
            CmpOp::Gt => value > threshold,
            CmpOp::Ge => value >= threshold,
            CmpOp::Lt => value < threshold,
            CmpOp::Le => value <= threshold,
            CmpOp::Eq => (value - threshold).abs() < f64::EPSILON,
            CmpOp::Ne => (value - threshold).abs() >= f64::EPSILON,
        }
    }
}

fn default_severity() -> String {
    "warning".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlarmRule {
    pub id: String,
    #[serde(default)]
    pub device_id: Option<String>,
    pub metric: String,
    pub op: CmpOp,
    pub threshold: f64,
    #[serde(default = "default_severity")]
    pub severity: String,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveAlarm {
    pub key: String,
    pub device_id: String,
    pub rule: String,
    pub severity: String,
    pub message: String,
    pub since: String,
    pub value: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct AlarmsFile {
    #[serde(default)]
    webhook_url: Option<String>,
    #[serde(default)]
    data_loss_seconds: Option<u64>,
    #[serde(default)]
    rules: Vec<AlarmRule>,
}

struct AlarmChange {
    state: &'static str,
    device_id: String,
    rule: String,
    severity: String,
    message: String,
    value: Option<f64>,
}

pub struct AlarmEngine {
    rules: Vec<AlarmRule>,
    data_loss_seconds: Option<u64>,
    webhook_url: Option<String>,
    active: Mutex<HashMap<String, ActiveAlarm>>,
}

impl AlarmEngine {
    pub fn load(path: &Path) -> Arc<Self> {
        let cfg: AlarmsFile = if path.exists() {
            match std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|s| serde_json::from_str::<AlarmsFile>(&s).map_err(|e| e.to_string()))
            {
                Ok(c) => c,
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "config de alarmas inválida; usando por defecto");
                    AlarmsFile {
                        data_loss_seconds: Some(900),
                        ..Default::default()
                    }
                }
            }
        } else {
            AlarmsFile {
                data_loss_seconds: Some(900),
                ..Default::default()
            }
        };
        if !cfg.rules.is_empty() || cfg.webhook_url.is_some() {
            info!(
                rules = cfg.rules.len(),
                data_loss_seconds = ?cfg.data_loss_seconds,
                webhook = cfg.webhook_url.is_some(),
                "motor de alarmas cargado"
            );
        }
        Arc::new(Self {
            rules: cfg.rules,
            data_loss_seconds: cfg.data_loss_seconds,
            webhook_url: cfg.webhook_url,
            active: Mutex::new(HashMap::new()),
        })
    }

    pub fn active(&self) -> Vec<ActiveAlarm> {
        let map = self.active.lock().expect("mutex alarmas envenenado");
        let mut out: Vec<ActiveAlarm> = map.values().cloned().collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    pub async fn on_measurement(&self, store: &Store, m: &Measurement) {
        let mut changes = Vec::new();
        {
            let mut active = self.active.lock().expect("mutex alarmas envenenado");
            for rule in &self.rules {
                if let Some(filter) = &rule.device_id {
                    if filter != &m.device_id {
                        continue;
                    }
                }
                let value = match m.metrics.get(&rule.metric) {
                    Some(MetricValue::Number(v)) => *v,
                    _ => continue,
                };
                let key = format!("{}:{}", m.device_id, rule.id);
                let triggered = rule.op.matches(value, rule.threshold);
                if triggered {
                    let message = rule.message.clone().unwrap_or_else(|| {
                        format!(
                            "{} {} {} ({})",
                            rule.metric, op_text(rule.op), rule.threshold, value
                        )
                    });
                    match active.get_mut(&key) {
                        Some(a) => a.value = Some(value),
                        None => {
                            let alarm = ActiveAlarm {
                                key: key.clone(),
                                device_id: m.device_id.clone(),
                                rule: rule.id.clone(),
                                severity: rule.severity.clone(),
                                message: message.clone(),
                                since: Utc::now().to_rfc3339(),
                                value: Some(value),
                            };
                            active.insert(key, alarm);
                            changes.push(AlarmChange {
                                state: "raised",
                                device_id: m.device_id.clone(),
                                rule: rule.id.clone(),
                                severity: rule.severity.clone(),
                                message,
                                value: Some(value),
                            });
                        }
                    }
                } else if active.remove(&key).is_some() {
                    changes.push(AlarmChange {
                        state: "cleared",
                        device_id: m.device_id.clone(),
                        rule: rule.id.clone(),
                        severity: rule.severity.clone(),
                        message: format!("Alarma {} normalizada", rule.id),
                        value: Some(value),
                    });
                }
            }
        }
        for change in changes {
            if let Err(e) = store.insert_event(
                &change.device_id,
                &change.rule,
                &change.severity,
                &change.message,
                change.state,
            ) {
                warn!(error = %e, "no se pudo guardar evento de alarma");
            }
            if change.state == "raised" {
                warn!(
                    device = %change.device_id,
                    rule = %change.rule,
                    severity = %change.severity,
                    message = %change.message,
                    "ALARMA"
                );
            } else {
                info!(device = %change.device_id, rule = %change.rule, "alarma normalizada");
            }
            self.notify(&change).await;
        }
    }

    /// Comprueba dispositivos sin datos recientes.
    pub async fn check_data_loss(&self, store: &Store) {
        let Some(limit) = self.data_loss_seconds else {
            return;
        };
        let devices = match store.list_devices() {
            Ok(d) => d,
            Err(e) => {
                warn!(error = %e, "no se pudieron listar dispositivos para data loss");
                return;
            }
        };
        let now = Utc::now();
        let mut changes = Vec::new();
        {
            let mut active = self.active.lock().expect("mutex alarmas envenenado");
            for d in devices {
                let key = format!("{}:data_loss", d.id);
                let stale = d
                    .last_seen
                    .as_deref()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|ts| now.signed_duration_since(ts.with_timezone(&Utc)))
                    .map(|age| age > ChronoDuration::seconds(limit as i64))
                    .unwrap_or(false);
                if stale && !active.contains_key(&key) {
                    let message = format!("Sin datos del dispositivo {} (> {limit} s)", d.id);
                    active.insert(
                        key.clone(),
                        ActiveAlarm {
                            key,
                            device_id: d.id.clone(),
                            rule: "data_loss".to_string(),
                            severity: "critical".to_string(),
                            message: message.clone(),
                            since: now.to_rfc3339(),
                            value: None,
                        },
                    );
                    changes.push(AlarmChange {
                        state: "raised",
                        device_id: d.id,
                        rule: "data_loss".to_string(),
                        severity: "critical".to_string(),
                        message,
                        value: None,
                    });
                } else if !stale && active.remove(&key).is_some() {
                    changes.push(AlarmChange {
                        state: "cleared",
                        device_id: d.id,
                        rule: "data_loss".to_string(),
                        severity: "critical".to_string(),
                        message: "Datos recibidos de nuevo".to_string(),
                        value: None,
                    });
                }
            }
        }
        for change in changes {
            let _ = store.insert_event(
                &change.device_id,
                &change.rule,
                &change.severity,
                &change.message,
                change.state,
            );
            if change.state == "raised" {
                warn!(device = %change.device_id, message = %change.message, "ALARMA");
            } else {
                info!(device = %change.device_id, "alarma de pérdida de datos normalizada");
            }
            self.notify(&change).await;
        }
    }

    async fn notify(&self, change: &AlarmChange) {
        let Some(url) = self.webhook_url.clone() else {
            return;
        };
        let payload = serde_json::json!({
            "event": change.state,
            "device_id": change.device_id,
            "rule": change.rule,
            "severity": change.severity,
            "message": change.message,
            "value": change.value,
            "ts": Utc::now().to_rfc3339(),
        });
        let body = payload.to_string();
        let result = tokio::task::spawn_blocking(move || {
            std::process::Command::new("curl")
                .arg("-sS")
                .arg("--max-time")
                .arg("5")
                .arg("-X")
                .arg("POST")
                .arg("-H")
                .arg("Content-Type: application/json")
                .arg("--data")
                .arg(body)
                .arg(url)
                .output()
        })
        .await;
        match result {
            Ok(Ok(out)) if out.status.success() => {}
            Ok(Ok(out)) => warn!(
                code = out.status.code(),
                stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                "webhook de alarma devolvió error"
            ),
            Ok(Err(e)) => warn!(error = %e, "no se pudo ejecutar curl para el webhook"),
            Err(e) => warn!(error = %e, "fallo interno enviando webhook"),
        }
    }
}

fn op_text(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Gt => ">",
        CmpOp::Ge => ">=",
        CmpOp::Lt => "<",
        CmpOp::Le => "<=",
        CmpOp::Eq => "==",
        CmpOp::Ne => "!=",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solarhub_core::Measurement;

    fn tmp_db(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "solarhub-alarm-{name}-{}.db",
            std::process::id()
        ))
    }

    #[tokio::test]
    async fn alarma_por_umbral_y_normaliza() {
        let path = tmp_db("threshold");
        let _ = std::fs::remove_file(&path);
        let store = Store::open(&path).unwrap();
        let cfg_path = std::env::temp_dir().join(format!(
            "solarhub-alarm-cfg-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &cfg_path,
            r#"{
              "data_loss_seconds": null,
              "rules": [
                {"id": "temp_alta", "metric": "temperature_c", "op": "gt", "threshold": 60}
              ]
            }"#,
        )
        .unwrap();
        let engine = AlarmEngine::load(&cfg_path);

        let mut m = Measurement::new("inv-1", "MUST", "PV3900", "eybond", "relay");
        m.metrics.insert("temperature_c".into(), MetricValue::Number(65.0));
        engine.on_measurement(&store, &m).await;
        assert_eq!(engine.active().len(), 1);
        let events = store.list_events(10).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].state, "raised");

        m.metrics.insert("temperature_c".into(), MetricValue::Number(40.0));
        engine.on_measurement(&store, &m).await;
        assert!(engine.active().is_empty());
        let events = store.list_events(10).unwrap();
        assert_eq!(events[0].state, "cleared");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&cfg_path);
    }

    #[test]
    fn comparadores() {
        assert!(CmpOp::Gt.matches(2.0, 1.0));
        assert!(CmpOp::Le.matches(1.0, 1.0));
        assert!(!CmpOp::Lt.matches(1.0, 1.0));
    }
}
