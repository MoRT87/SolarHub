# Otras marcas y adaptadores

Diseño pensado para que añadir un inversor de otra marca sea escribir un
adaptador (y, si hace falta, un transporte), sin tocar núcleo, BD ni UI.

## Contrato de adaptador

```python
# adapters/base.py (propuesta)
from dataclasses import dataclass
from typing import Protocol, Iterable, AsyncIterator

@dataclass
class Measurement:
    ts: str
    metrics: dict[str, float | int | str]
    quality: str = "ok"
    raw: dict | None = None

class Adapter(Protocol):
    name: str                       # "eybond", "modbus_rtu", "pi30", ...
    brands: list[str]               # ["MUST", "Axpert", ...]
    capabilities: set[str]          # {"read"} | {"read", "control"}

    async def run(self, emit) -> None:        # bucle principal
        ...
    async def write(self, key: str, value) -> None:  # solo si control
        ...
```

- El hub instancia adaptadores desde configuración (`devices.yaml` o tabla
  `devices`): `{id, adapter, transport, params}`.
- Cada adaptador declara su mapa de métricas → claves canónicas
  (ver `docs/ARQUITECTURA.md`).
- Los transportes son reutilizables: `tcp-relay`, `tcp-client`, `serial`,
  `modbus-tcp`, `mqtt`, `http-poll`.

## Tipos de integración por marca

| Vía | Marcas / ejemplos | Notas |
|-----|-------------------|-------|
| **EyBond (relay TCP/AT+binario)** | MUST actual, PowMr, Anenji, EASUN, Victor, Kevolt… con dongle EyBond | Empezar aquí (F1/F2). Comunidad: `ha-eybond-local`, `ha-dessmonitor`. |
| **RS485 Modbus RTU** | Deye/Sunsynk, Growatt, Solis, Sofar, GoodWe (algunos), MUST (según modelo) | Adaptador USB-RS485 en host cercano o ESP32 con WiFi-serial. Mapas de registros por modelo. |
| **PI30 / PI18 (Axpert)** | MUST PV18/PH18/PV19, Axpert, PowMr, Mecer, EASUN | Comandos ASCII tipo `QPIGS`, `QPIGS2`, `QMOD`, `QPIRI`; control con `POP`, `PBC`, etc. por RS485/USB. Muy documentado (proyectos `mpp-solar`, `solariot`). |
| **Solarman V5 (dongle WiFi)** | Muchos dongles Solarman/SmartESS | Protocolo TCP en puerto 8899 del dongle; reverse engineering público. |
| **Modbus TCP / MQTT** | Victron (Cerbo GX), SMA, Fronius | Victron: Modbus TCP, MQTT y VRM API; ideal para validar el adaptador "cloud/cliente". |
| **APIs de nube** | Growatt, SolarEdge, Fronius, Victron VRM | Solo como último recurso; depende de credenciales y cambios del fabricante. |
| **MQTT genérico** | gateways propios, ESPHome, Tasmota | El hub se suscribe y normaliza. |

## Prioridad sugerida de adaptadores

1. `eybond` — inversor actual (relay primero, local después).
2. `pi30` por RS485/USB — mismo inversor por vía alternativa y toda la familia
   Axpert/PowMr/MUST; permite control fiable.
3. `modbus_rtu` genérico + mapa Deye (muy extendido en España) o Growatt.
4. `solarman_v5` o `mqtt` para validar integración de terceros.

## Consideraciones por adaptador

- **Numeración de registros**: en Modbus, cuidado con offset 0/1 y con el orden
  de palabras (big/little endian) en valores de 32 bits.
- **Sondeo**: no saturar el bus RS485; ciclos de 1–5 s para valores en vivo y
  lecturas lentas para totales de energía.
- **Control**: escribir solo parámetros con soporte confirmado por el modelo y
  con verificación de lectura posterior.
- **Modelo = mapa de registros**: mantener los mapas como datos (YAML/JSON) y
  versionarlos; tests con tramas de ejemplo.

## Añadir una marca nueva (checklist)

1. Identificar el transporte (RS485, WiFi, nube) y documentarlo en `docs/`.
2. Capturar intercambios reales y añadirlos como fixtures en `tests/`.
3. Implementar/parametrizar el adaptador con mapa de métricas.
4. Verificar valores contra pantalla/app y anotar diferencias.
5. Añadir entrada de dispositivo de ejemplo en `devices.example.yaml`.
6. Probar que el resto del hub no cambió (regresión de normalización/API).
