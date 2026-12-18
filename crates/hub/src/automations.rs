//! Automatizaciones básicas: cuando se cumple una condición sobre una métrica,
//! ejecuta una acción (escritura en un adaptador o registro de evento).

use crate::alarms::CmpOp;
use crate::AdapterMap;
use serde::Deserialize;
use solarhub_core::{Measurement, MetricValue, Store};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{info, warn};

fn default_true() -> bool {
    true
}
fn default_cooldown() -> u64 {
    60
}

#[derive(Debug, Clone, Deserialize)]
pub struct Automation {
    pub id: String,
    #[serde(default)]
    pub device_id: Option<String>,
    pub metric: String,
    pub op: CmpOp,
    pub threshold: f64,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_cooldown")]
    pub cooldown_seconds: u64,
    #[serde(rename = "then")]
    pub action: Action,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Write {
        device_id: String,
        key: String,
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        value_metric: Option<String>,
    },
    Log {
        #[serde(default)]
        message: Option<String>,
    },
}

#[derive(Debug, Default, Deserialize)]
struct AutomationsFile {
    #[serde(default)]
    automations: Vec<Automation>,
}

pub struct AutomationEngine {
    automations: Vec<Automation>,
    last_run: Mutex<HashMap<String, Instant>>,
}

impl AutomationEngine {
    pub fn load(path: &Path) -> Arc<Self> {
        let cfg: AutomationsFile = if path.exists() {
            match std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|s| {
                    serde_json::from_str::<AutomationsFile>(&s).map_err(|e| e.to_string())
                }) {
                Ok(c) => c,
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "config de automatizaciones inválida");
                    AutomationsFile::default()
                }
            }
        } else {
            AutomationsFile::default()
        };
        if !cfg.automations.is_empty() {
            info!(count = cfg.automations.len(), "automatizaciones cargadas");
        }
        Arc::new(Self {
            automations: cfg.automations,
            last_run: Mutex::new(HashMap::new()),
        })
    }

    pub async fn on_measurement(&self, store: &Store, adapters: &AdapterMap, m: &Measurement) {
        for a in &self.automations {
            if !a.enabled {
                continue;
            }
            if let Some(filter) = &a.device_id {
                if filter != &m.device_id {
                    continue;
                }
            }
            let value = match m.metrics.get(&a.metric) {
                Some(MetricValue::Number(v)) => *v,
                _ => continue,
            };
            if !a.op.matches(value, a.threshold) {
                continue;
            }
            let key = format!("{}:{}", m.device_id, a.id);
            {
                let mut last = self.last_run.lock().expect("mutex automation envenenado");
                if let Some(prev) = last.get(&key) {
                    if prev.elapsed() < Duration::from_secs(a.cooldown_seconds) {
                        continue;
                    }
                }
                last.insert(key, Instant::now());
            }
            match &a.action {
                Action::Log { message } => {
                    let msg = message
                        .clone()
                        .unwrap_or_else(|| format!("Automatización {} ejecutada", a.id));
                    info!(automation = %a.id, device = %m.device_id, "{msg}");
                    let _ = store.insert_event(
                        &m.device_id,
                        &format!("automation:{}", a.id),
                        "info",
                        &msg,
                        "triggered",
                    );
                }
                Action::Write {
                    device_id,
                    key: reg_key,
                    value: fixed,
                    value_metric,
                } => {
                    let val = if let Some(v) = fixed {
                        Some(v.clone())
                    } else if let Some(metric) = value_metric {
                        m.metrics.get(metric).and_then(|v| match v {
                            MetricValue::Number(n) => Some(format!("{n}")),
                            MetricValue::Bool(b) => Some(b.to_string()),
                            MetricValue::Text(t) => Some(t.clone()),
                        })
                    } else {
                        None
                    };
                    let Some(val) = val else {
                        warn!(automation = %a.id, "acción write sin value/value_metric");
                        continue;
                    };
                    match adapters.get(device_id) {
                        Some(adapter) => match adapter.write(reg_key, &val).await {
                            Ok(()) => {
                                info!(automation = %a.id, device = %device_id, key = %reg_key, value = %val, "escritura ejecutada");
                                let _ = store.insert_event(
                                    device_id,
                                    &format!("automation:{}", a.id),
                                    "info",
                                    &format!("write {reg_key}={val}"),
                                    "triggered",
                                );
                            }
                            Err(e) => {
                                warn!(automation = %a.id, device = %device_id, error = %e, "fallo en acción write");
                                let _ = store.insert_event(
                                    device_id,
                                    &format!("automation:{}", a.id),
                                    "warning",
                                    &format!("write {reg_key} falló: {e}"),
                                    "failed",
                                );
                            }
                        },
                        None => {
                            warn!(automation = %a.id, device = %device_id, "adaptador no encontrado");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use solarhub_core::{Adapter, Capabilities, Measurement};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;

    struct StubAdapter {
        calls: Arc<Mutex<Vec<(String, String)>>>,
        counter: AtomicUsize,
    }

    #[async_trait]
    impl Adapter for StubAdapter {
        fn name(&self) -> &'static str {
            "stub"
        }
        fn brands(&self) -> &'static [&'static str] {
            &["Test"]
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                read: true,
                control: true,
            }
        }
        async fn run(&self, _emit: mpsc::Sender<Measurement>) -> anyhow::Result<()> {
            Ok(())
        }
        async fn write(&self, key: &str, value: &str) -> anyhow::Result<()> {
            self.counter.fetch_add(1, Ordering::SeqCst);
            self.calls
                .lock()
                .unwrap()
                .push((key.to_string(), value.to_string()));
            Ok(())
        }
    }

    #[tokio::test]
    async fn dispara_escritura_con_cooldown() {
        let path = std::env::temp_dir().join(format!(
            "solarhub-auto-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let store = Store::open(&path).unwrap();
        let cfg = std::env::temp_dir().join(format!(
            "solarhub-auto-cfg-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &cfg,
            r#"{
              "automations": [
                {
                  "id": "surplus",
                  "metric": "pv1_power_w",
                  "op": "gt",
                  "threshold": 1000,
                  "cooldown_seconds": 3600,
                  "then": {"type": "write", "device_id": "inv-2", "key": "load_power_w", "value": "500"}
                }
              ]
            }"#,
        )
        .unwrap();
        let engine = AutomationEngine::load(&cfg);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let stub = Arc::new(StubAdapter {
            calls: calls.clone(),
            counter: AtomicUsize::new(0),
        });
        let mut map: HashMap<String, Arc<dyn Adapter>> = HashMap::new();
        map.insert("inv-2".to_string(), stub.clone());
        let adapters: AdapterMap = Arc::new(map);

        let mut m = Measurement::new("inv-1", "MUST", "PV3900", "eybond", "relay");
        m.metrics.insert("pv1_power_w".into(), MetricValue::Number(1500.0));
        engine.on_measurement(&store, &adapters, &m).await;
        engine.on_measurement(&store, &adapters, &m).await;
        assert_eq!(stub.counter.load(Ordering::SeqCst), 1);
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            &[("load_power_w".to_string(), "500".to_string())]
        );
        let events = store.list_events(10).unwrap();
        assert_eq!(events[0].state, "triggered");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&cfg);
    }
}
