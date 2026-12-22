"""Synthetic order book, event by event.

Nothing here hard-codes a price-impact law. Orders arrive (market orders as a
two-sided Hawkes process), queues grow and shrink, and the price moves only when
a queue empties. OFI's beta and Kyle's lambda are therefore *measured* from this
market, the same way they would be from a real one.

A hidden fair value F drifts under a three-state volatility regime. Informed
orders lean toward F and liquidity providers cancel in front of it, so the mid
follows F with a lag. `coupling=0` cuts that link and leaves no information.

Prices are in ticks, sizes in round lots (100 shares).
"""
from dataclasses import dataclass, field
import math
import numpy as np
from numba import njit

MKT_BUY, MKT_SELL, ADD_BID, ADD_ASK, CXL_BID, CXL_ASK, UP_BID, DN_ASK = range(8)


@dataclass
class Params:
    mo: tuple = (0.09, 0.22, 0.45)          # base market orders per second per side: calm, active, stress
    a_self: float = 0.90
    a_cross: float = 0.24
    beta: float = 2.0                       # branching = (0.90 + 0.24) / 2 = 0.57
    add: tuple = (2.2, 3.6, 5.0)            # limit orders per second per side at the touch
    depth: tuple = (22.0, 15.0, 6.0)        # typical queue, lots
    refill: tuple = (4.0, 3.0, 1.2)         # orders per second per side stepping inside a wide spread
    vol: tuple = (0.45, 0.90, 2.4)          # fair-value s.d., ticks per sqrt(second)
    hazard: tuple = (1 / 1500, 1 / 900, 1 / 1500, 1 / 300)   # calm>active, active>calm, active>stress, stress>active
    coupling: float = 1.0
    shock: tuple = (0., 0., 1., 1., 0., 1.)  # start, end, depth x, refill x, fair-value jump, sell-order x


@dataclass
class Tape:
    t: np.ndarray
    kind: np.ndarray
    pb: np.ndarray
    qb: np.ndarray
    pa: np.ndarray
    qa: np.ndarray
    size: np.ndarray
    fair: np.ndarray
    regime: np.ndarray
    fills: np.ndarray = field(default=None)   # injected orders: lots, average price

    @property
    def mid(self):
        return 0.5 * (self.pb + self.pa)

    def grid(self, dt=1.0, T=None):
        """Index of the last event at or before each grid time (dt, 2dt, ...)."""
        g = np.arange(dt, (T or self.t[-1]) + 1e-9, dt)
        return g, np.maximum(np.searchsorted(self.t, g, "right") - 1, 0)


@njit(cache=True)
def _geo(mean):
    return 1.0 + math.floor(math.log(1.0 - np.random.random()) / math.log(1.0 - 1.0 / max(mean, 1.0001)))


@njit(cache=True)
def _run(T, seed, p0, z0, mo, a_self, a_cross, beta, add, depth, refill, vol, haz, coup, shock, inj_t, inj_n, cap):
    np.random.seed(seed)
    t_, k_, pb_, qb_ = np.empty(cap), np.empty(cap, np.int8), np.empty(cap), np.empty(cap)
    pa_, qa_, s_, f_, z_ = np.empty(cap), np.empty(cap), np.empty(cap), np.empty(cap), np.empty(cap, np.int8)
    fills = np.zeros((inj_t.size, 2))
    pb, pa = p0, p0 + 1.0
    F, z = p0 + 0.5, z0
    qb, qa = depth[z], depth[z]
    hb = hs = 0.0
    t, n, j = 0.0, 0, 0
    jumped = False
    r = np.empty(8)

    def dep(z, on):
        return depth[z] * (shock[2] if on else 1.0)

    while n < cap - 64:
        on = shock[0] <= t < shock[1]
        if on and not jumped:
            F += shock[4]
            jumped = True
        gap = F - 0.5 * (pb + pa)
        g = coup * max(-4.0, min(4.0, gap))
        lean = math.exp(0.30 * g)
        D = dep(z, on)
        R = refill[z] * (shock[3] if on else 1.0) * (pa - pb - 1.0)
        base_b = mo[z] + coup * 0.16 * min(max(gap - 0.5, 0.0), 5.0)
        base_s = (mo[z] + coup * 0.16 * min(max(-gap - 0.5, 0.0), 5.0)) * (shock[5] if on else 1.0)
        r[0] = base_b + a_self * hb + a_cross * hs
        r[1] = base_s + a_self * hs + a_cross * hb
        r[2], r[3] = add[z] * lean, add[z] / lean
        r[4], r[5] = add[z] * 1.05 * qb / D / lean, add[z] * 1.05 * qa / D * lean
        r[6], r[7] = R * lean, R / lean
        tot = r.sum()
        dt = np.random.exponential(1.0 / tot)

        own = j < inj_t.size and inj_t[j] <= t + dt
        if own:
            dt = max(inj_t[j] - t, 0.0)
        t += dt
        if t >= T:
            break
        F += vol[z] * math.sqrt(dt) * np.random.standard_normal()
        u = np.random.random()
        if z == 0:
            if u < haz[0] * dt:
                z = 1
        elif z == 1:
            if u < haz[1] * dt:
                z = 0
            elif u < (haz[1] + haz[2]) * dt:
                z = 2
        elif u < haz[3] * dt:
            z = 1
        d = math.exp(-beta * dt)
        drop = (a_self + a_cross) * (hb + hs) * (1 - d)
        hb *= d
        hs *= d

        size = 0.0
        if own:
            k = 0 if inj_n[j] > 0 else 1
            size = abs(inj_n[j])
        else:
            u = np.random.random() * tot
            if u >= tot - drop:          # thinning: the Hawkes part decayed while we waited
                continue
            r[0] -= (a_self * hb + a_cross * hs) * (1 / d - 1) if d > 0 else 0.0
            r[1] -= (a_self * hs + a_cross * hb) * (1 / d - 1) if d > 0 else 0.0
            k, c = 0, r[0]
            while u > c and k < 7:
                k += 1
                c += r[k]
            size = _geo(2.2)

        if k <= 1:                       # market order: walk the book
            left, cash = size, 0.0
            while left > 0:
                q = qa if k == 0 else qb
                x = min(left, q)
                cash += x * (pa if k == 0 else pb)
                left -= x
                if k == 0:
                    qa -= x
                    if qa <= 0:
                        pa += 1
                        qa = _geo(0.6 * D)
                else:
                    qb -= x
                    if qb <= 0:
                        pb -= 1
                        qb = _geo(0.6 * D)
            if own:
                fills[j, 0], fills[j, 1] = size, cash / size
                j += 1
            if k == 0:
                hb += 1
            else:
                hs += 1
        elif k == 2:
            qb += size
        elif k == 3:
            qa += size
        elif k == 4:
            size = min(size, qb)
            qb -= size
            if qb <= 0:
                pb -= 1
                qb = _geo(0.6 * D)
        elif k == 5:
            size = min(size, qa)
            qa -= size
            if qa <= 0:
                pa += 1
                qa = _geo(0.6 * D)
        elif k == 6:
            pb += 1
            qb = size
        else:
            pa -= 1
            qa = size
        t_[n], k_[n], pb_[n], qb_[n], pa_[n], qa_[n] = t, k, pb, qb, pa, qa
        s_[n], f_[n], z_[n] = size, F, z
        n += 1
    return t_[:n], k_[:n], pb_[:n], qb_[:n], pa_[:n], qa_[:n], s_[:n], f_[:n], z_[:n], fills


def session(T=23400.0, seed=0, p=None, price=10000.0, regime=0, orders=None):
    """One session. `orders` is a list of (time, signed lots) sent as market orders into the live book."""
    p = p or Params()
    a = lambda v: np.asarray(v, float)
    o = np.asarray(orders if orders is not None and len(orders) else np.empty((0, 2)), float).reshape(-1, 2)
    return Tape(*_run(float(T), int(seed), float(price), int(regime), a(p.mo), p.a_self, p.a_cross, p.beta, a(p.add),
                      a(p.depth), a(p.refill), a(p.vol), a(p.hazard), float(p.coupling), a(p.shock),
                      o[:, 0].copy(), o[:, 1].copy(), int(60 * T + 20000)))
