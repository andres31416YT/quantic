"""S9: costo de llenar cada bloque con spam según el objetivo de la tarifa base.

Modelo (sin dependencias, aritmética entera igual a `quantic-consensus`):
- El atacante llena cada bloque hasta el límite duro vigente con tx híbridas reales
  (1 entrada, 2 salidas: 7.550 B y 2.021 vB, medidas con quantic-testkit).
- Paga base + 1 quanta/vB de propina por cada vbyte.
- La base sigue `next_base_fee` (fees.rs) y el límite sigue `limits` (blocksize.rs):
  1,25 × mediana de los últimos 720 tamaños, entre 4 MB y 8 MB. Antes del ataque, la
  ventana está llena de bloques de 1 MB (uso normal bajo).
- El ataque termina cuando no puede pagar la base (no hay tope de presupuesto: se mide
  cuánto cuesta y hasta dónde sube la base).

Uso: python3 s9_costo_spam.py  → tabla para 100 bloques (~3 h 20 min) y 720 bloques (24 h).
"""

TX_BYTES, TX_VBYTES = 7_550, 2_021
MIN_BASE_FEE = 1
MIN_BLOCK, MAX_BLOCK, WINDOW = 4_000_000, 8_000_000, 720
QUANTA = 100_000_000
TIP = 1


def next_base_fee(base, used, target):
    """Copia de quantic_consensus::fees::next_base_fee (división entera hacia cero)."""
    if target == 0:
        return max(base, MIN_BASE_FEE)
    num = base * (used - target)
    q = abs(num) // target
    q = q if num >= 0 else -q
    delta = abs(q) // 8 * (1 if q >= 0 else -1)
    if used > target:
        delta = max(delta, 1)
    elif used < target:
        delta = min(delta, -1)
    return max(MIN_BASE_FEE, base + delta)


def hard_limit(sizes):
    w = sorted(sizes[-WINDOW:])
    m = w[len(w) // 2] if w else 0
    return min(max(m * 5 // 4, MIN_BLOCK), MAX_BLOCK)


def run(objetivo, blocks):
    """objetivo(limite_duro, vbytes, bytes) -> (usado, objetivo) en la unidad de cada variante."""
    sizes = [1_000_000] * WINDOW
    base, cost = MIN_BASE_FEE, 0
    for _ in range(blocks):
        lim = hard_limit(sizes)
        ntx = lim // TX_BYTES
        used_b, used_vb = ntx * TX_BYTES, ntx * TX_VBYTES
        cost += (base + TIP) * used_vb
        sizes.append(used_b)
        used, target = objetivo(lim, used_vb, used_b)
        base = next_base_fee(base, used, target)
    return cost / QUANTA, base


VARIANTES = [
    ("Código de #24 (vbytes contra límite/2)", lambda lim, vb, b: (vb, lim // 2)),
    ("6,4 MB fijo (#20)", lambda lim, vb, b: (b, MAX_BLOCK // 5 * 4)),
    ("0,8 × límite vigente, en bytes", lambda lim, vb, b: (b, lim * 4 // 5)),
    ("límite/2, en bytes (elegido)", lambda lim, vb, b: (b, lim // 2)),
]


SUMINISTRO = 21_000_000  # cota holgada: la emisión llega a ~12,2 M QTIC al pasar a la cola


def miles(x):
    return f"{x:,.0f}".replace(",", ".")


def costo(x):
    return "más que toda la emisión" if x > SUMINISTRO else f"{x:,.1f}".replace(",", " ").replace(".", ",").replace(" ", ".")


def base(b):
    return miles(b) if b < 10**12 else f"≈ 10^{len(str(b)) - 1}"


if __name__ == "__main__":
    print(f"{'Objetivo':42} | {'100 bloques (QTIC)':>18} | {'base tras 100':>13} | {'24 h (QTIC)':>23} | {'base tras 24 h':>14}")
    for nombre, f in VARIANTES:
        c100, b100 = run(f, 100)
        c720, b720 = run(f, 720)
        print(f"{nombre:42} | {costo(c100):>18} | {base(b100):>13} | {costo(c720):>23} | {base(b720):>14}")
