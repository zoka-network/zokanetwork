"""Simula la ASERT de Zoka Quantic con bloques al azar (punto 3.3 de
docs/PRUEBA-CARGA-2026-12-13.md, decisión D14 de docs/HOJA-MAINNET.md).

Tres casos, cada uno con vida media de 1 h (testnet) y de 30 min (mainnet):

  apertura  la red abre con N bits y una potencia H fija: cuánto tardan los
            bloques 2 y 3, cuántos salen en la primera hora y de más en el
            primer día, y los 30 bloques más rápidos (un pago vence a los 30).
  minero    una red en equilibrio recibe un minero grande 8 h y lo pierde.
  estable   potencia fija: el intervalo, los bloques lentos y cuánto varía
            la dificultad.

La ASERT va en punto flotante (la del nodo es entera, src/quantic/difficulty.rs):
para medir intervalos alcanza. Sin dependencias:

    python scripts/prueba-carga/simular-dificultad.py [corridas]
"""

import math
import random
import statistics as st
import sys

T = 120  # segundos por bloque
MIN_BITS = 12  # piso de la dificultad
HALF_LIVES = (3600, 1800)


def q(xs, p):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(p * len(xs)))]


def work(bits, time_delta, height_delta, tau):
    """Hashes esperados de un bloque: 2^bits corrido por la ASERT, con piso."""
    return 2.0 ** max(bits - (time_delta - T * height_delta) / tau, MIN_BITS)


def opening(rng, hashrate, bits, tau, hours=24):
    """Horas de los bloques desde la apertura (t = 0), del bloque 2 en adelante.
    Los bloques 2 y 3 piden la dificultad inicial; la ASERT se ancla en el 2."""
    now, times = 0.0, []
    while now < hours * 3600:
        if len(times) < 2:
            w = 2.0 ** bits
        else:
            w = work(bits, times[-1] - times[0], len(times) - 1, tau)
        now += rng.expovariate(hashrate / w)
        t = int(now)
        if times:
            last = sorted(times[-11:])
            t = max(t, last[len(last) // 2] + 1)  # después de la mediana
        times.append(t)
    return times


def opening_case(rng, runs):
    print("== apertura ==")
    print("H/s | bits | vida media | bloque 3 (min, mediana / 5 % peor) | bloques 1.a hora (30 previstos)"
          " | de más en 24 h | 30 bloques más rápidos en 6 h (s)")
    for hashrate in (300, 1_000, 3_000, 10_000, 30_000, 100_000):
        for bits in (16, 18):
            for tau in HALF_LIVES:
                third, first_hour, extra, w30 = [], [], [], []
                for _ in range(runs):
                    ts = opening(rng, hashrate, bits, tau)
                    third.append(ts[1] / 60)
                    first_hour.append(sum(t < 3600 for t in ts))
                    extra.append(sum(t < 86_400 for t in ts) - 720)
                    six = [t for t in ts if t < 6 * 3600]
                    w30.append(min((six[i + 30] - six[i] for i in range(len(six) - 30)), default=0))
                print(f"{hashrate} | {bits} | {tau // 60} min | {st.median(third):.1f} / {q(third, .95):.1f}"
                      f" | {st.median(first_hour):.0f} | {st.median(extra):+.0f} | {st.median(w30):.0f}")


def big_miner(rng, base, big, tau, hours_on=8, hours_off=8):
    """Una red en equilibrio con `base` H/s; a t = 0 entra `big` H/s más y se
    va a las `hours_on` horas. Devuelve las horas de los bloques."""
    eq = math.log2(T * base)
    leave = hours_on * 3600
    now, n, times = 0.0, 0, []
    while now < (hours_on + hours_off) * 3600:
        w = 2.0 ** max(eq - (now - T * n) / tau, MIN_BITS)
        rate = (base + big) / w if now < leave else base / w
        dt = rng.expovariate(rate)
        if now < leave <= now + dt:  # se va a mitad de bloque: sin memoria
            dt = (leave - now) + rng.expovariate(base / w)
        now += dt
        n += 1
        times.append(now)
    return times


def big_miner_case(rng, runs):
    print("\n== minero grande 8 h ==")
    print("base H/s | entra H/s | vida media | bloques de más mientras mina | 30 bloques más rápidos (s)"
          " | al irse: bloque más largo (min) | bloques en las 2 h siguientes (60 previstos)"
          " | horas hasta volver a 120 s")
    for base, big in ((100, 1_200), (40, 1_400), (3_000, 30_000)):
        for tau in HALF_LIVES:
            cols = [[] for _ in range(5)]
            for _ in range(runs):
                times = big_miner(rng, base, big, tau)
                on = [t for t in times if t < 8 * 3600]
                off = [t for t in times if t >= 8 * 3600]
                gaps = [b - a for a, b in zip([on[-1]] + off, off)]
                back = 0.0
                for i in range(10, len(off)):
                    if (off[i] - off[i - 10]) / 10 > 360:  # 10 bloques a más de 6 min
                        back = (off[i] - 8 * 3600) / 3600
                cols[0].append(len(on) - 8 * 30)
                cols[1].append(min(on[i + 30] - on[i] for i in range(len(on) - 30)))
                cols[2].append(max(gaps[:20]) / 60)
                cols[3].append(sum(t < 10 * 3600 for t in off))
                cols[4].append(back)
            print(f"{base} | {big} | {tau // 60} min | " + " | ".join(f"{st.median(c):.1f}" for c in cols))


def steady_case(rng, days):
    print("\n== potencia estable ==")
    print("vida media | intervalo medio (s) | más de 10 min (%) | más de 20 min (%) | la dificultad varía (±%)")
    for tau in HALF_LIVES:
        eq = math.log2(T * 1_000.0)
        gaps, exps = [], []
        for _ in range(days):
            now, n, e = 0.0, 0, eq
            while now < 86_400:
                dt = rng.expovariate(1_000.0 / 2.0 ** e)
                now += dt
                n += 1
                gaps.append(dt)
                exps.append(e - eq)
                e = eq - (now - T * n) / tau
        print(f"{tau // 60} min | {st.mean(gaps):.1f} | {100 * sum(g > 600 for g in gaps) / len(gaps):.2f}"
              f" | {100 * sum(g > 1200 for g in gaps) / len(gaps):.3f} | {100 * (2 ** st.pstdev(exps) - 1):.1f}")
    print("\nUn bloque fechado adelante abarata el siguiente 2^(adelanto / vida media) veces:")
    for ahead in (7200, 1800):
        print(f"  {ahead // 60} min adelante: " + ", ".join(
            f"vida media {tau // 60} min -> {2 ** (ahead / tau):.1f} veces" for tau in HALF_LIVES))


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    runs = int(sys.argv[1]) if len(sys.argv) > 1 else 200
    rng = random.Random(1312)
    opening_case(rng, runs)
    big_miner_case(rng, runs)
    steady_case(rng, runs)
