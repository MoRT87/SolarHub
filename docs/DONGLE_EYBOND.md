# Dongle EyBond WFBLE.DTU.Module

Ficha genérica de los dongles EyBond utilizados por MUST y otras marcas. Los
valores concretos de versión corresponden a un módulo `WFBLE.DTU.Module-x02`
de ejemplo; cada equipo puede reportar otros.

## Datos del módulo

| Campo | Ejemplo / valor observado |
|-------|----------------------------|
| Tipo (`DTUTYPE`) | `WFBLE.DTU.Module-x02` |
| Hardware (`HWVER`) | `8.0.0.1` |
| Firmware (`FWVER`) | `8.50.18.3` |
| AT (`ATVER`) | `1.14` |
| PN (`DTUPN`) | cadena de 18 caracteres (identificador del colector) |
| UART | `19200,8,1,NONE` |
| Módulo | Wi-Fi 2,4 GHz b/g/n + BLE 5.1 |
| Plataforma cloud | **ValueCloud** → app **SmartValue** (`com.eybond.smartvalue`) |
| Servidores | `iot.eybond.com:18899` (primario); `iot3.eybond.com:38899` (secundario) |
| Conexión | TCP persistente saliente; reconecta si se corta |

> El PN es un identificador único del colector: no debe publicarse en el repo
> ni en logs compartidos. En tests y ejemplos se usa un valor ficticio.

## Plataforma correcta (ValueCloud / SmartValue)

Los módulos `WFBLE.DTU.Module` están dados de alta en **ValueCloud** y usan la
app **SmartValue**. Otras apps del ecosistema (por ejemplo SmartESS/DESSMonitor)
pueden rechazarlos con un mensaje del tipo *"This data collector is not
supported on this platform"*: no indica un fallo del inversor ni de la red.

## Conectividad y red

- El dongle **inicia** la conexión saliente hacia `iot.eybond.com:18899` y/o
  `iot3.eybond.com:38899`. Necesita salida a internet (o al hub local si se
  redirige).
- Si está en una VLAN con **hotspot cautivo**, el hotspot puede rechazar sus
  conexiones TCP. Soluciones:
  - `ip-binding` con `type=bypassed` para la MAC del dongle (solo si está en la
    VLAN pública), o
  - moverlo a una VLAN IoT/servidores con salida permitida.
- En pruebas sobre un módulo concreto, los puertos locales habituales
  (80, 443, 502, 8080, 8899, 9000) estaban cerrados. Las vías locales
  conocidas son interceptar su TCP saliente (relay) o el modo BLE "Local mode"
  de la app.

## Comandos AT observados

```
Servidor → dongle                          Dongle → servidor
AT+DTUPN?                                  AT+DTUPN:<PN>
AT+ATVER?                                  AT+ATVER:1.14
AT+FWVER?                                  AT+FWVER:8.50.18.3
AT+WFSS?                                   AT+WFSS:<rssi>
AT+BTSSS?                                  AT+BTSSS:R001
AT+CLDSRVHOST1?                            AT+CLDSRVHOST1:iot.eybond.com,18899,TCP
AT+UART?                                   AT+UART:19200,8,1,NONE
AT+ENUPMODE?                               AT+ENUPMODE:OFF
AT+LEDCTR=COM,ON                           AT+LEDCTR:W001
AT+SYST=<YYYYMMDDhhmmss>                   AT+SYST:W000
```

`W000` = éxito, `W001` = fallo (según manual EyBond).

## Tramas binarias: Modbus RTU

Tras el handshake AT, el canal binario transporta **Modbus RTU estándar**
(slave `0x04`, función `0x03`) entre la nube y el inversor; el dongle hace de
puente TCP ↔ UART. Los CRC-16/MODBUS validan.

- Petición del servidor, 8 bytes: p. ej. `04 03 4e 27 00 01 23 7c`
  (`slave=4`, `fn=3`, inicio `0x4e27`, 1 registro, CRC `0x7c23`).
- Respuesta del dongle: `04 03 <byte_count> <datos...> <crc>`; p. ej.
  `04 03 02 ff ff 75 f4`.
- Ver `docs/PROTOCOLOS_EYBOND.md` para las direcciones observadas, el mapa de
  registros MUST PV/PH18 y las referencias externas. El parser
  `solarhub_adapter_eybond::modbus` ya valida CRC y peticiones/respuestas; el
  decodificador de magnitudes queda como siguiente paso de F2.

## Prueba de interceptación validada

Redirigiendo temporalmente el tráfico saliente del dongle con `dst-nat` a un
servidor TCP local de prueba e inyectando preguntas AT, el dongle responde
(`AT+DTUTYPE:WFBLE.DTU.Module-x02`, `AT+HWVER:8.0.0.1`, etc.). Esto confirma
que el relay local es viable sin tocar el firmware del dongle.
