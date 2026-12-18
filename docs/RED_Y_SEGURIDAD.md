# Red y seguridad

## Topología de referencia

La integración no depende de una red concreta, pero el diseño asume una
segmentación habitual:

- Router **MikroTik** (RouterOS 7.x o compatible) con al menos dos VLANs:
  - **VLAN privada / servidores**: donde vive el hub (`HUB_IP`, idealmente con
    IP fija o reserva DHCP).
  - **VLAN pública / invitados**: donde está el inversor/dongle
    (`INVERTER_IP`), a menudo tras un hotspot.
- Reglas de bloqueo bidireccional entre ambas subredes (pública → privada y
  privada → pública), de modo que solo se permite lo imprescindible.
- Si el inversor está detrás de un hotspot, el dongle necesita poder salir a
  internet: añadir un `ip-binding` con `type=bypassed` para su MAC (o sacarlo
  de la VLAN con hotspot).

No uses rangos `/8` ni `accept` amplios entre VLANs: rompen la segmentación.

## Dónde vive el servicio

### Opción A — servicio en VLAN privada (recomendado para empezar)

El hub corre en un host de la VLAN privada (`HUB_IP`). El dongle está en la
pública, así que se necesitan **solo** estas reglas estrechas en el MikroTik
(todas marcadas con comentario `solarhub` para poder retirarlas).

Sustituye `EYBOND_IP_1` / `EYBOND_IP_2` por las IPs resueltas de
`iot.eybond.com` e `iot3.eybond.com` (puertos `18899` y `38899`), e
`INVERTER_IP` / `HUB_IP` por las reales:

```rsc
# 1) Redirigir las conexiones del dongle a EyBond hacia el hub
/ip firewall nat add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=EYBOND_IP_1 dst-port=18899 \
    to-addresses=HUB_IP to-ports=18899 comment="solarhub"
/ip firewall nat add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=EYBOND_IP_2 dst-port=38899 \
    to-addresses=HUB_IP to-ports=38899 comment="solarhub"

# 2) Permitir SOLO ese flujo (y su vuelta) a través del bloqueo público→privado
/ip firewall filter add chain=forward action=accept protocol=tcp \
    src-address=INVERTER_IP dst-address=HUB_IP dst-port=18899,38899 comment="solarhub"
/ip firewall filter add chain=forward action=accept protocol=tcp \
    src-address=HUB_IP dst-address=INVERTER_IP src-port=18899,38899 comment="solarhub"
```

Los `accept` deben ir **antes** de las reglas `drop` correspondientes (usar
`place-before` o el orden adecuado). Hay una plantilla en
[`deploy/mikrotik/solarhub.rsc`](../deploy/mikrotik/solarhub.rsc).

Ventajas: no se toca la VLAN privada más allá de un host y dos puertos.

A tener en cuenta:
- El `dst-nat` usa IPs fijas resueltas al aplicar las reglas. Si EyBond cambia
  de IP, hay que actualizarlas. Alternativa: actualizar una `address-list` por
  script, o hacer override de DNS local (menos fiable si el dongle trae IP
  fija).
- Si el hub está en otra máquina, documentar su IP fija o reserva DHCP.
- Rollback:
  ```rsc
  /ip firewall filter remove [find comment~"solarhub"]
  /ip firewall nat remove [find comment="solarhub"]
  ```
- **Nunca** añadir un `accept` amplio pública→privada para que funcione.
- Aplicar las reglas **solo** cuando el hub esté escuchando y con
  `restart: unless-stopped`: si el hub cae con el `dst-nat` activo, el dongle
  pierde la conexión con la nube.

### Opción B — VLAN IoT dedicada (medio plazo)

Crear una VLAN propia (p. ej. `10.30.0.0/24`) para inversor y hub:
- Mover el cable del AP del inversor a un puerto de esa VLAN (o reasignar
  PVID) y sacar el inversor de la VLAN pública de invitados.
- DHCP propio; reglas de salida del hub solo para MQTT/alertas.
- Ventaja: deja de compartir red con invitados y desaparece la necesidad del
  bypass del hotspot para el inversor.
- Coste: tocar VLANs del switch, DHCP y reglas del router.

## Seguridad del servicio

- El hub **no** debe publicarse a internet directamente. Si se quiere ver desde
  fuera, hacerlo a través de un reverse proxy con TLS y autenticación o por VPN
  (p. ej. WireGuard en el router).
- API con token; dashboard con login.
- No guardar credenciales de nube en el repo; usar `.env` y secretos fuera de
  git.
- Contenedores sin privilegios (`USER hub`, uid 1000); el único que necesita
  acceso a dispositivo es el de RS485 (`/dev/ttyUSB0`).
- Logs con rotación; los crudos pueden contener el PN del dongle u otros
  identificadores: no publicarlos.
- Si el inversor sigue en la VLAN pública, mantener su `ip-binding` bypassed
  mientras necesite salir a internet; si se mueve a la VLAN dedicada, retirarlo.
