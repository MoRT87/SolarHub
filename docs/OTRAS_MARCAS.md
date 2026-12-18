# Otras marcas y adaptadores

Diseño pensado para que añadir un inversor de otra marca sea escribir un crate
de adaptador (y, si hace falta, un transporte), sin tocar núcleo, BD ni UI.

## Contrato de adaptador (Rust)

```rust
// crates/core/src/adapter.rs
use async_trait::async_trait;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub struct Capabilities {
    pub read: bool,
    pub control: bool,
}

#[async_trait]
pub trait Adapter: Send + Sync {
    fn name(&self) -> &'static str;          // "eybond", "modbus-rtu", "pi30"
    fn brands(&self) -> &'static [&'static str];
    fn capabilities(&self) -> Capabilities;

    /// Bucle principal: emite medidas hasta cancelación/shutdown.
    async fn run(&self, emit: mpsc::Sender<Measurement>) -> anyhow::Result<()>;

    /// Escritura de parámetros; solo adaptadores con `control`.
    async fn write(&self, key: &str, value: MetricValue) -> anyhow::Result<()> {
        anyhow::bail!("control no soportado por {}", self.name())
    }
}
```

- El `hub` instancia adaptadores desde configuración (`devices.yaml` o tabla
  `devices`): `{id, adapter, transport, params}`.
- Cada adaptador declara su mapa de métricas → claves canónicas
  (ver `docs/ARQUITECTURA.md`).
- Los transportes son reutilizables (`crate transport`): `tcp-relay`,
  `tcp-client`, `serial`, `modbus-tcp`, `mqtt`, `http-poll`.
- Registro explícito en `hub` (match por nombre) o con `inventory` si se quiere
  autoregistro; empezar simple.

## Tipos de integración por marca

| Vía | Marcas / ejemplos | Notas |
|-----|-------------------|-------|
| **EyBond (relay TCP/AT+binario)** | Inversores con dongle EyBond (MUST, PowMr, Anenji, EASUN, Victor, Kevolt… según modelo) | Empezar aquí (F1/F2). Comunidad: `ha-eybond-local`, `ha-dessmonitor` (referencia de protocolo, en Python). |
| **RS485 Modbus RTU** | Deye/Sunsynk, Growatt, Solis, Sofar, GoodWe (algunos), MUST (según modelo) | Adaptador USB-RS485 en host cercano o ESP32 con WiFi-serial. Mapas de registros por modelo. `tokio-modbus` + `tokio-serial`. |
| **PI30 / PI18 (Axpert)** | MUST PV18/PH18/PV19, Axpert, PowMr, Mecer, EASUN | Comandos ASCII tipo `QPIGS`, `QPIGS2`, `QMOD`, `QPIRI`; control con `POP`, `PBC`, etc. por RS485/USB. Referencia: proyectos `mpp-solar`, `solariot` (Python). |
| **Solarman V5 (dongle WiFi)** | Muchos dongles Solarman/SmartESS | Protocolo TCP en puerto 8899 del dongle; reverse engineering público (librerías Python de referencia). |
| **Modbus TCP / MQTT** | Victron (Cerbo GX), SMA, Fronius | Victron: Modbus TCP, MQTT y VRM API; ideal para validar el adaptador "cloud/cliente". |
| **APIs de nube** | Growatt, SolarEdge, Fronius, Victron VRM | Solo como último recurso; depende de credenciales y cambios del fabricante. |
| **MQTT genérico** | gateways propios, ESPHome, Tasmota | El hub se suscribe y normaliza. |

## Implementados

- **`solarhub-adapter-eybond`** (`crates/adapters/eybond`): relay/servidor
  local EyBond + Modbus RTU + mapa MUST PV/PH18/PV3900.
- **`solarhub-adapter-pi30`** (`crates/adapters/pi30`): protocolo ASCII
  PI30/PI18 (Axpert/MUST/PowMr/Mecer/EASUN) sobre TCP, `QPIGS` + `QMOD`.
  Pendiente validar con hardware real y añadir soporte serial directo.
- **`solarhub-adapter-modbus`** (`crates/adapters/modbus`): Modbus TCP genérico
  con perfiles JSON (`devices.json` / `profile_file`) y escritura FC06 en
  registros `writable`. Perfil de ejemplo experimental:
  `profiles/deye_lv.json`.

Los adaptadores se cargan desde `data/devices.json` (ver
`devices.example.json`) y emiten `Measurement` al mismo almacén/API/dashboard.
El control se expone en `POST /api/v1/devices/{id}/write` y las
automatizaciones pueden escribir en adaptadores con `control: true`.

## Prioridad sugerida de adaptadores

1. `eybond` — inversores con dongle EyBond (relay o modo local).
2. `pi30` por RS485/USB — misma familia Axpert/MUST/PowMr; permite control
   fiable (implementado sobre TCP; falta serial directo).
3. `modbus-rtu` genérico + mapa Deye (muy extendido en España) o Growatt.
4. `solarman-v5` o `mqtt` para validar integración de terceros.

## Consideraciones por adaptador

- **Numeración de registros**: en Modbus, cuidado con offset 0/1 y con el orden
  de palabras (big/little endian) en valores de 32 bits.
- **Sondeo**: no saturar el bus RS485; ciclos de 1–5 s para valores en vivo y
  lecturas lentas para totales de energía.
- **Control**: escribir solo parámetros con soporte confirmado por el modelo y
  con verificación de lectura posterior.
- **Modelo = mapa de registros**: mantener los mapas como datos (YAML/JSON) y
  versionarlos; tests con tramas de ejemplo en `tests/fixtures/`.

## Añadir una marca nueva (checklist)

1. Identificar el transporte (RS485, WiFi, nube) y documentarlo en `docs/`.
2. Capturar intercambios reales y añadirlos como fixtures en `tests/fixtures/`.
3. Implementar/parametrizar el crate del adaptador con mapa de métricas.
4. Verificar valores contra pantalla/app y anotar diferencias.
5. Añadir entrada de dispositivo de ejemplo en `devices.example.yaml`.
6. Probar que el resto del hub no cambió (regresión de normalización/API).
