# Política de seguridad

## Reportar una vulnerabilidad

No abra un issue público. Repórtela de forma privada con
[**Report a vulnerability**](https://github.com/andres31416YT/quantic/security/advisories/new)
(pestaña *Security* del repositorio): solo los mantenedores ven el reporte.
Respondemos en 72 h. Divulgación coordinada a 90 días.

## Alcance prioritario

1. Aceptar un bloque o transacción inválidos (división de consenso, inflación, robo).
2. Fallos de verificación en ML-DSA, SLH-DSA o el combinador híbrido.
3. Ataques al transporte P2P (descifrado, suplantación, eclipse).
4. Denegación de servicio que tumbe nodos con poco costo.

## Reglas del proyecto

- Ningún cambio puede **bajar** la seguridad (categoría NIST, umbral de ataque, defensas).
- Las dependencias criptográficas están fijadas con `=` y solo se actualizan con revisión de dos personas.
- Mainnet exige la verificación doble de ML-DSA (`--features production`).
