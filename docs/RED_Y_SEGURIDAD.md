# Red y seguridad

## Topología actual (resumen)

- Router MikroTik `10.128.197.10` (RouterOS 7.25.3).
- **VLAN privada** (`10.128.197.0/24`, gw `.10`, VLAN 1): portátil `.165`,
  Redmi `.167`, etc. Salida a internet por `wlan1`.
- **VLAN pública** (`10.10.0.0/23`, gw `.1`, VLAN 20): invitados/hotspot y el
  inversor (`10.10.0.14`).
- Reglas de bloqueo:
  - pública → privada (`10.10.0.0/23` → `10.128.197.0/24`) `drop`
  - privada → pública (`10.128.197.0/24` → `10.10.0.0/23`) `drop`
- Hotspot `virgen-hotspot` sobre `vlan20-public`; el inversor está como
  `ip-binding type=bypassed` (imprescindible para que salga a EyBond).
- Pendiente de revisar (no bloquea): `allowed_external` incluye
  `10.128.0.0/16`; conviene comprobar que no contradice la segmentación.

## Dónde vive el servicio

### Opción A — servicio en VLAN privada (recomendado para empezar)

El hub corre en un host de la VLAN privada (p. ej. `10.128.197.x`). El dongle
está en la pública, así que se necesitan **solo** estas reglas estrechas en el
MikroTik (todas marcadas con comentario `invhub` para poder retirarlas):

```
# 1) Redirigir las conexiones del dongle a EyBond hacia el hub
/ip firewall nat add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=47.83.156.159 dst-port=18899 \
    to-addresses=10.128.197.XX to-ports=18899 comment="invhub"
/ip firewall nat add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=8.218.123.48 dst-port=38899 \
    to-addresses=10.128.197.XX to-ports=38899 comment="invhub"

# 2) Permitir SOLO ese flujo (y su vuelta) a través del bloqueo público→privado
/ip firewall filter add chain=forward action=accept protocol=tcp \
    src-address=10.10.0.14 dst-address=10.128.197.XX dst-port=18899,38899 comment="invhub"
/ip firewall filter add chain=forward action=accept protocol=tcp \
    src-address=10.128.197.XX dst-address=10.10.0.14 src-port=18899,38899 comment="invhub"
```

(Colocar los `accept` antes de las reglas de `drop` correspondientes, con
`place-before`.)

Ventajas: no se toca la VLAN privada más allá de un host y dos puertos.

A tener en cuenta:
- El `dst-nat` usa IPs fijas resueltas hoy (`47.83.156.159`, `8.218.123.48`).
  Si EyBond cambia de IP, hay que actualizar las reglas. Alternativa: resolver
  y actualizar una `address-list` por script, o hacer override de DNS local
  (menos fiable si el dongle trae IP fija).
- Si el hub está en otra máquina, documentar su IP fija o reserva DHCP.
- Rollback: `/ip firewall filter remove [find comment~"invhub"]` y
  `/ip firewall nat remove [find comment="invhub"]`.
- **Nunca** añadir un `accept` amplio pública→privada para que funcione.

### Opción B — VLAN IoT dedicada (medio plazo)

Crear una VLAN propia (p. ej. VLAN 30, `10.30.0.0/24`) para inversor y hub:
- Mover el cable del AP del inversor a un puerto de esa VLAN (o reasignar
  PVID) y sacar el inversor de la VLAN pública de invitados.
- DHCP propio; reglas de salida del hub solo para MQTT/alertas.
- Ventaja: deja de compartir red con invitados y desaparece el bypass del
  hotspot para el inversor.
- Coste: tocar VLANs del switch (solo por web), DHCP y reglas del router.

## Seguridad del servicio

- El hub **no** debe publicarse a internet directamente. Si se quiere ver desde
  fuera, hacerlo a través del Caddy existente (`carta_edge`) en un subdominio
  con autenticación, o por VPN (WireGuard en el MikroTik).
- API con token; dashboard con login.
- No guardar credenciales de nube en el repo; usar `.env` y secretos fuera de
  git.
- Contenedores sin privilegios; el único que necesita acceso a dispositivo es
  el de RS485 (`/dev/ttyUSB0`).
- Logs con rotación; los crudos pueden contener el PN del dongle: no
  publicarlos.

## Notas sobre hotspot

- El `ip-binding` bypassed del inversor se mantiene mientras el inversor esté
  en la VLAN pública.
- Si se opta por la Opción B, quitar el `bypassed` solo cuando el inversor ya
  esté en la VLAN dedicada (si no, se queda sin red).
