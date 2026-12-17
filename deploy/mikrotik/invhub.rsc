# Reglas MikroTik F1: redirigir el tráfico del dongle EyBond al hub local.
#
# Sustituir HUB_IP por la IP del host del hub (VLAN privada).
# Aplicar SOLO cuando el hub esté escuchando en 18899/38899.
# Rollback:
#   /ip firewall filter remove [find comment~"invhub"]
#   /ip firewall nat remove [find comment="invhub"]
#
# Requisitos:
# - El inversor conserva su ip-binding bypassed del hotspot.
# - Las reglas accept van ANTES de los drop público->privada / privada->pública.

/ip firewall nat
add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=47.83.156.159 dst-port=18899 \
    to-addresses=HUB_IP to-ports=18899 comment="invhub"
add chain=dstnat action=dst-nat protocol=tcp \
    dst-address=8.218.123.48 dst-port=38899 \
    to-addresses=HUB_IP to-ports=38899 comment="invhub"

# El orden real: colocar los accept delante de las reglas de drop existentes
# (usar place-before con el número/ID de la regla "VLAN publica no accede...").
/ip firewall filter
add chain=forward action=accept protocol=tcp \
    src-address=10.10.0.14 dst-address=HUB_IP dst-port=18899,38899 \
    place-before=0 comment="invhub"
add chain=forward action=accept protocol=tcp \
    src-address=HUB_IP dst-address=10.10.0.14 src-port=18899,38899 \
    place-before=0 comment="invhub"
