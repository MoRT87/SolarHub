# Reglas MikroTik F1: redirigir el tráfico del dongle EyBond al hub local.
#
# Sustituir:
#   HUB_IP       -> IP del host del hub (VLAN privada)
#   INVERTER_IP  -> IP del inversor/dongle (VLAN pública)
#   EYBOND_IP_1  -> IP resuelta de iot.eybond.com
#   EYBOND_IP_2  -> IP resuelta de iot3.eybond.com
#
# Aplicar SOLO cuando el hub esté escuchando en 18899/38899 y con
# `restart: unless-stopped`. Si el hub cae con el dst-nat activo, el dongle
# pierde la nube.
#
# Rollback:
#   /ip firewall filter remove [find comment~"solarhub"]
#   /ip firewall nat remove [find comment~"solarhub"]
#
# Requisitos:
# - Si el inversor está tras un hotspot, conserva su ip-binding bypassed.
# - Las reglas accept van ANTES de los drop público->privada / privada->pública.

/ip firewall nat
add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=EYBOND_IP_1 dst-port=18899 \
    to-addresses=HUB_IP to-ports=18899 comment="solarhub"
add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=EYBOND_IP_2 dst-port=38899 \
    to-addresses=HUB_IP to-ports=38899 comment="solarhub"

# El orden real: colocar los accept delante de las reglas de drop existentes
# (usar place-before con el número/ID de la regla de bloqueo correspondiente).
/ip firewall filter
add chain=forward action=accept protocol=tcp \
    src-address=INVERTER_IP dst-address=HUB_IP dst-port=18899,38899 \
    place-before=0 comment="solarhub"
add chain=forward action=accept protocol=tcp \
    src-address=HUB_IP dst-address=INVERTER_IP src-port=18899,38899 \
    place-before=0 comment="solarhub"
