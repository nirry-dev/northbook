"""The ten models running online from one stream of quotes and trades.

`quote` and `trade` are the only inputs, so a simulated session and IBKR's
reqTickByTickData feed drive exactly the same code. No order is ever sent: the
market maker is a shadow that fills only when the queue ahead of it is gone.

Internally prices are ticks and sizes are round lots; 1 tick x 1 lot = $1.
"""
import math
import time
from collections import deque
import numpy as np
from ..lab.book import FEE_ADD, FEE_SELL, FEE_TAKE
from ..models import almgren, bayes, garch, hawkes, hmm, kalman, kyle, montecarlo, ofi

H = 30                 # forecast horizon, seconds
MARK = 10              # seconds after a fill at which its edge is measured
PARENT = 1200          # length of each execution programme, seconds
FAR = 0.001            # a trade further outside the quote than this share of the price was agreed elsewhere or earlier


class Shadow:
    """Two resting orders with queue positions. Mirrors lab.book._maker, driven by quotes and trades."""
    def __init__(self, lots=3, latency=0.15):
        self.lots, self.lat = lots, latency
        self.px, self.ahead, self.left = [None, None], [0.0, 0.0], [0.0, 0.0]
        self.want, self.due = [None, None], math.inf
        self.q = self.cash = self.fees = 0.0
        self.hit = None                      # side a trade just hit, until the next quote
        self.fills = []

    def ask_for(self, t, bid, ask):
        self.want, self.due = [bid, ask], t + self.lat

    def _place(self, book):
        for d in (0, 1):
            if self.want[d] != self.px[d]:
                self.px[d] = self.want[d]
                self.left[d] = self.lots if self.px[d] is not None else 0.0
                if self.px[d] is not None:
                    best, size = book[2 * d], book[2 * d + 1]
                    better = self.px[d] > best if d == 0 else self.px[d] < best
                    self.ahead[d] = size if self.px[d] == best else 0.0 if better else math.inf
        self.due = math.inf

    def _fill(self, t, d, n):
        if n <= 0:
            return
        s = 1 if d == 0 else -1
        fee = n * (FEE_ADD + (FEE_SELL if d else 0))
        self.q += s * n
        self.cash -= s * n * self.px[d]
        self.fees += fee
        self.left[d] -= n
        if self.fills and self.fills[-1][:2] == (t, s):      # one trade filling the rest of the same order
            n += self.fills.pop()[3]
        self.fills.append((t, s, self.px[d], n, FEE_ADD + (FEE_SELL if d else 0)))
        if self.left[d] <= 0:
            self.px[d] = None

    def trade(self, t, book, d, size):
        """A market order of `size` hit side d (0 = bids) of `book`, the quotes before it."""
        if t >= self.due:
            self._place(book)
        self.hit = d
        if self.px[d] is None:
            return
        best = book[2 * d]
        if self.px[d] == best:
            n = min(self.left[d], max(0.0, size - self.ahead[d]))
            self.ahead[d] = max(0.0, self.ahead[d] - size)
            self._fill(t, d, n)
        elif (self.px[d] > best) == (d == 0):
            self._fill(t, d, min(self.left[d], size))

    def quote(self, t, old, new):
        if t >= self.due:
            self._place(old)
        for d in (0, 1):
            p = self.px[d]
            if p is None:
                continue
            b0, q0, b1, q1 = old[2 * d], old[2 * d + 1], new[2 * d], new[2 * d + 1]
            if self.hit == d:
                through = b1 < p <= b0 if d == 0 else b1 > p >= b0
                if through:
                    self._fill(t, d, self.left[d])
                    continue
            elif self.hit is None and p == b0 and q0 > 0:
                gone = q0 if b1 != b0 and ((b1 < b0) == (d == 0)) else max(0.0, q0 - q1) if b1 == b0 else 0.0
                self.ahead[d] *= 1 - gone / q0
            if self.ahead[d] == math.inf and p == b1:
                self.ahead[d] = q1
        self.hit = None

    def flatten(self, book):
        n = abs(self.q)
        if n:
            self.cash += self.q * (book[0] if self.q > 0 else book[2])
            self.fees += n * (FEE_TAKE + (FEE_SELL if self.q > 0 else 0))
            self.q = 0.0


class Engine:
    def __init__(self, tick=0.01, lot=100, gamma=0.01, budget=400.0, seed=0):
        self.tick, self.lot, self.gamma, self.budget = tick, lot, gamma, budget
        self.rng = np.random.default_rng(seed)
        self.book = None
        self.now = 0
        self.sec = dict(ofi=0.0, buy=0.0, sell=0.0, px=math.nan, n=0)
        self.S = {k: deque(maxlen=7200) for k in ("mid", "px", "ofi", "flow", "qi", "level", "lb", "ls", "f", "alpha", "depth")}
        self.trades = deque(maxlen=20000)
        self.R = np.zeros(2)
        self.rt = 0.0
        self.shadow = Shadow()
        self.log, self.pending = deque(maxlen=60), deque()
        self.level = self.hawkes = self.garch = self.hmm = None
        self.x = self.p = None
        self.bars, self.rv = [], []
        self.var = None                       # variance forecast for the current 30 s bar, ticks^2
        self.state = None
        self.k = 1.5
        self.w, self.fits = np.zeros(4), np.zeros((2, 4))
        self.said, self.miss, self.moves, self.clip = deque(), np.zeros(3), 0.0, 0.0
        self.fit = {}
        self.edge = bayes.prior_for(1.0, 50)
        self.raw = bayes.prior_for(1.0, 50)
        self.last_fill = 0
        self.ew = 0.0
        self.cap = 9.0
        self.mc = self.ac = self.kyle = self.ofi = None
        self.n = dict(quotes=0, trades=0, signed=0, refits=0)
        self.ms = {}

    # --- input --------------------------------------------------------------
    def quote(self, t, bid, bid_size, ask, ask_size):
        self.advance(t)
        b = (round(bid / self.tick), bid_size / self.lot, round(ask / self.tick), ask_size / self.lot)
        self.n["quotes"] += 1
        if self.book:
            o = self.book
            e = 0.0
            if b[0] >= o[0]: e += b[1]
            if b[0] <= o[0]: e -= o[1]
            if b[2] <= o[2]: e -= b[3]
            if b[2] >= o[2]: e += o[3]
            self.sec["ofi"] += e
            self.shadow.quote(t, o, b)
        self.book = b

    def trade(self, t, price, size):
        self.advance(t)
        if not self.book:
            return
        p, n = price / self.tick, size / self.lot
        mid = 0.5 * (self.book[0] + self.book[2])
        if max(p - self.book[2], self.book[0] - p) > max(FAR * mid, 5 * (self.book[2] - self.book[0])):
            return
        d = 1 if p > mid else 0 if p < mid else None          # 1: a buyer lifted the ask. Trades at the mid stay unsigned
        self.n["trades"] += 1
        self.sec["px"] = p
        if d is None:
            return
        self.n["signed"] += 1
        self.sec["buy" if d else "sell"] += n
        side = 0 if d else 1                                  # Hawkes mark: 0 buys, 1 sells
        # Prints from one sweep arrive together. They are one order, and counting each would make the fit see infinitely fast excitement.
        if not (self.trades and self.trades[-1][1] == side and t - self.trades[-1][0] < 1e-3):
            if self.hawkes:
                self.R *= math.exp(-self.hawkes.beta * (t - self.rt))
            self.rt = t
            self.R[side] += 1
            self.trades.append((t, side))
        self.shadow.trade(t, self.book, d, n)

    def advance(self, t):
        while self.now + 1 <= t:
            self.now += 1
            if self.book:
                self._second(self.now)

    # --- once a second --------------------------------------------------------
    def _second(self, t):
        S, s, b = self.S, self.sec, self.book
        mid = 0.5 * (b[0] + b[2])
        S["mid"].append(mid); S["px"].append(s["px"]); S["ofi"].append(s["ofi"]); S["flow"].append(s["buy"] - s["sell"])
        S["qi"].append((b[1] - b[3]) / (b[1] + b[3])); S["depth"].append(0.5 * (b[1] + b[3]))
        n = len(S["mid"])
        # 6. Kalman
        if self.level:
            self.p += self.level.q
            if s["px"] == s["px"]:
                k = self.p / (self.p + self.level.r)
                self.x += k * (s["px"] - self.x)
                self.p *= 1 - k
        S["level"].append(self.x if self.level else mid)
        # 4. Hawkes
        lam = np.array([1.0, 1.0])
        if self.hawkes:
            lam = self.hawkes.intensity(self.R * math.exp(-self.hawkes.beta * (t - self.rt)))
        S["lb"].append(float(lam[0])); S["ls"].append(float(lam[1]))
        # 8. order-flow imbalance
        self.ew += (1 - math.exp(-1 / 5)) * (s["ofi"] - self.ew)
        f = (S["level"][-1] - mid, self.ew / (self.fit.get("depth") or 15.0), float((lam[0] - lam[1]) / lam.sum()), S["qi"][-1])
        S["f"].append(f)
        self.sec = dict(ofi=0.0, buy=0.0, sell=0.0, px=math.nan, n=0)
        # 2. GARCH on 30 s bars, 3. HMM on one-minute volatility
        if n > 30 and t % 30 == 0:
            r = mid - S["mid"][-31]
            self.bars.append(r)
            if self.garch:
                self.var = self.garch.step(self.var, r)
        if n > 60 and t % 60 == 0:
            m = np.array([S["mid"][i] for i in range(-61, 0)])
            v = math.log(float((np.diff(m) ** 2).sum()) + 1)
            self.rv.append(v)
            if self.hmm:
                self.state = self.hmm.step(self.state, v)
        if n >= 1800:
            self._refit(t)
        alpha = self._fuse(mid, f)
        S["alpha"].append(alpha)
        if self.garch and self.hmm:
            self._policy(t, mid, alpha)

    def _timed(self, name, f):
        t = time.perf_counter()
        out = f()
        self.ms[name] = 1000 * (time.perf_counter() - t)
        self.n["refits"] += 1
        return out

    def _say(self, t, who, text):
        self.log.append((t, who, text))

    def _tail(self, k, n):
        d = self.S[k]
        return np.array([d[i] for i in range(-min(n, len(d)), 0)])

    def _refit(self, t):
        first = self.level is None
        if first or t % 120 == 0:
            self.fit["depth"] = float(self._tail("depth", 1800).mean())
            y = self._tail("px", 1800)
            self.level = self._timed("Kalman", lambda: kalman.fit_level(y))
            if first:
                self.x, self.p = float(self.S["mid"][-1]), self.level.r
            self._say(t, "Kalman", f"gain {self.level.steady_gain:.2f}, noise {math.sqrt(self.level.r):.2f} ticks")
        if first or t % 120 == 40:
            # In a busy stock the trades that are kept don't reach back that far.
            T0 = max(t - 1500, self.trades[0][0]) if len(self.trades) == self.trades.maxlen else t - 1500
            z = [(a - T0, m) for a, m in self.trades if a > T0]
            if len(z) > 50:
                tt, mm = np.array([a for a, _ in z]), np.array([m for _, m in z])
                old = self.hawkes
                self.hawkes = self._timed("Hawkes", lambda: hawkes.fit(tt, mm, t - T0, 2, start=old))
                R = np.zeros(2)
                for a, m in z:
                    R[m] += math.exp(-self.hawkes.beta * (t - T0 - a))
                self.R, self.rt = R, t
                res = self.hawkes.residuals(tt, mm)
                self.fit["hawkes_mean"] = float(res.mean())
                self._say(t, "Hawkes", f"{len(z)} trades, each triggers {self.hawkes.branching:.2f} more")
        if len(self.bars) > 60 and (self.garch is None or t % 300 == 0):
            r = np.array(self.bars[-800:])
            old = self.garch
            self.garch = self._timed("GARCH", lambda: garch.fit(r, start=old))
            self.var = float(self.garch.variances(r)[-1])
            self._say(t, "GARCH", f"a {self.garch.alpha:.3f}, b {self.garch.beta:.3f}, half-life {self.garch.half_life:.0f} bars")
        if len(self.rv) > 30 and (self.hmm is None or t % 600 == 60):
            x = np.array(self.rv[-600:])
            old = self.hmm
            self.hmm = self._timed("HMM", lambda: hmm.fit(x, order="mean", iters=60, start=old))
            self.state = self.hmm.filter(x)[-1]
            self._say(t, "HMM", "minutes stay in state: " + ", ".join(f"{hmm.NAMES[i]} {1 / (1 - self.hmm.A[i, i]):.0f}" for i in range(3)))
        if first or t % 30 == 0:
            m = self._tail("mid", 3601)
            n = (len(m) - 1) // 10 * 10
            dp = np.diff(m[-n - 1::10])
            o, v = self._tail("ofi", n).reshape(-1, 10).sum(1), self._tail("flow", n).reshape(-1, 10).sum(1)
            self.ofi = dict(ofi.study(o, dp), x=o[-120:], y=dp[-120:])
            l, se, r2 = kyle.estimate(v, dp)
            self.kyle = dict(lam=l, se=se, r2=r2, x=v[-120:], y=dp[-120:], su=float(v.std()))
            d = np.array([1.0, 1.5, 2.0, 2.5, 3.0])
            mv = np.abs(np.diff(m))
            # Where the price hardly ever moves, a quote away from the best price is hardly ever reached.
            self.k = float(np.clip(-np.polyfit(d, np.log([(mv >= q - .5).mean() + 1e-5 for q in d]), 1)[0], 0.4, 4)) if (mv >= .5).sum() >= 10 else 4.0
        if first or t % 120 == 80:
            self._ridge(t)

    def _ridge(self, t):
        """Two forecasts of the mid move over the next H seconds: from all four signals, and from the balance of the book alone.
        The last H seconds have no label yet, so are left out."""
        F, m = self._tail("f", 3600), self._tail("mid", 3600)
        if len(F) < 900:
            return
        X, y = F[:-H], m[H:] - m[:-H]
        # One jump can outweigh an hour of ordinary moves, so the largest 1% count as the move just below them.
        self.clip = float(np.sort(np.abs(y))[int(.99 * (len(y) - 1))])
        y, b = np.clip(y, -self.clip, self.clip), X[:, 3]
        self.fits = self._timed("Fusion", lambda: np.array([np.linalg.solve(X.T @ X + 50 * np.eye(4), X.T @ y), [0, 0, 0, b @ y / (b @ b + 50)]]))
        self._say(t, "Fusion", f"{'all four signals' if self.miss[0] < self.miss[1] else 'the balance of the book alone'}, {100 * self.fit.get('r2', 0):.1f}% of the moves explained so far")

    def _fuse(self, mid, f):
        """The forecast from whichever fit has been closer so far. On recorded days the balance of the book alone did best, as the
        other signals added more noise than they told. In the simulated market all four did."""
        if not self.said and not self.fits.any():
            return 0.0
        if len(self.said) == H:
            y = min(max(mid - self.S["mid"][-1 - H], -self.clip), self.clip)
            self.miss += (y - self.said.popleft()) ** 2
            self.moves += y * y
            self.fit["r2"] = 1 - float(self.miss[2]) / max(self.moves, 1e-9)
        k = int(self.miss[0] >= self.miss[1])
        self.w = self.fits[k]
        a = self.fits @ f
        self.said.append(np.array([a[0], a[1], a[k]]))
        return float(a[k])

    # --- decisions ------------------------------------------------------------
    def _policy(self, t, mid, alpha):
        sh, var = self.shadow, self.var / 30
        # 1. Monte Carlo: loss on one lot held for 30 minutes sets how many lots the risk budget allows
        if self.mc is None or t % 15 == 0:
            r = np.array(self.bars[-800:])
            z = (r - self.garch.mean) / np.sqrt(self.garch.variances(r)[:-1])
            g = self.garch
            P = self._timed("Monte Carlo", lambda: montecarlo.fhs_paths(g.omega, g.alpha, g.beta, self.var, z, 60, 4000, self.rng))
            es, v, se = montecarlo.es_var(-P[:, -1])
            self.cap = float(np.clip(self.budget / es, 0, 15))
            h, edges = np.histogram(P[:, -1], 41, range=(-4 * P[:, -1].std(), 4 * P[:, -1].std()))
            self.mc = dict(es=es, var=v, se=se, hist=h, lo=float(edges[0]), hi=float(edges[-1]), paths=P[:24, 4::5], q=np.quantile(P[:, 4::5], [.025, .5, .975], axis=0))
        # 5. Bayes: edge of each fill, measured ten seconds later, before and after fees
        while self.last_fill < len(sh.fills) and sh.fills[self.last_fill][0] + MARK <= t:
            ft, s, px, n, fee = sh.fills[self.last_fill]
            i = int(ft) + MARK - t - 1
            e = s * (self.S["mid"][max(i, -len(self.S["mid"]))] - px)
            self.raw, self.edge = self.raw.update(e), self.edge.update(e - fee)
            self.last_fill += 1
        # 9. Avellaneda-Stoikov around the fused forecast, quiet in stress
        gate = 1 - float(self.state[2])
        lots, cap = sh.lots, max(sh.lots, math.floor(self.cap / sh.lots) * sh.lots)
        r = mid + gate * alpha - sh.q / lots * self.gamma * var * 60 * 10
        half = math.log1p(self.gamma / self.k) / self.gamma + 0.5 * self.gamma * var * 60
        b, a = min(math.floor(r - half + .5), self.book[2] - 1), max(math.ceil(r + half - .5), self.book[0] + 1)
        bid = None if sh.q >= cap or (gate < .5 and sh.q >= 0) else b
        ask = None if sh.q <= -cap or (gate < .5 and sh.q <= 0) else a
        sh.ask_for(t, bid, ask)
        self.quotes = dict(r=r, bid=bid, ask=ask, half=half, gate=gate, alpha=alpha)
        # 10. Almgren-Chriss: a rolling 20-minute sale of a tenth of recent volume, simulated against live quotes
        if self.ac is None or t - self.ac["t0"] >= PARENT:
            vol = np.abs(self._tail("flow", 1200)).sum()
            X = max(20, round(0.10 * vol / 10) * 10)
            eta = 30 * max(self.kyle["lam"], 1e-3)
            s = almgren.schedule(X, PARENT, 40, math.sqrt(var), eta, (2.0 / PARENT) ** 2 * eta / var)
            self.ac = dict(t0=t, X=X, s=s, arrive=mid, done=0, sold=0.0, cash=0.0)
            self._say(t, "Almgren-Chriss", f"new sale: {X * self.lot:,} shares in 20 min, expected cost ${s.cost:,.0f} +/- {s.sd:,.0f}")
        A = self.ac
        while A["done"] < 40 and t >= A["t0"] + A["s"].t[A["done"]]:
            n = float(A["s"].slices[A["done"]])
            extra = max(0.0, n - self.book[1]) / max(self.book[1], 1) / 2       # beyond the best bid, assume it walks down
            A["cash"] += n * (self.book[0] - extra - FEE_TAKE - FEE_SELL)
            A["sold"] += n
            A["done"] += 1

    # --- output -------------------------------------------------------------
    def ready(self):
        return self.garch is not None and self.hmm is not None and self.mc is not None

    def frame(self, heavy=False):
        """Everything the screen shows for this second. `heavy` adds the slower-moving pictures."""
        R = lambda v, d=2: None if v is None or v != v else round(float(v), d)
        A = lambda v, d=2: [R(q, d) for q in np.asarray(v, float).ravel()]
        b, sh, S, q = self.book, self.shadow, self.S, self.quotes
        mid = 0.5 * (b[0] + b[2])
        pnl = sh.cash + sh.q * mid
        f = S["f"][-1]
        o = dict(t=self.now, b=A(b, 0), mid=R(mid, 1), px=R(S["px"][-1], 0), lv=R(self.x, 2), kp=R(math.sqrt(self.p), 3), lb=R(S["lb"][-1]), ls=R(S["ls"][-1]),
                 of=R(S["ofi"][-1], 0), fl=R(S["flow"][-1], 0), f=A(f, 3), al=R(q["alpha"], 3), gt=R(q["gate"], 3), q=R(sh.q, 0), pg=R(pnl, 1), pn=R(pnl - sh.fees, 1),
                 r=R(q["r"]), qb=q["bid"], qa=q["ask"], hw=R(q["half"]), cap=R(self.cap, 1), sg=R(math.sqrt(self.var), 3), P=A(self.state, 3), nf=len(sh.fills),
                 ed=[R(self.edge.m, 4), R(self.edge.scale, 5), R(2 * self.edge.a, 0), R(self.edge.p_positive, 4), R(self.edge.size(), 3), self.edge.n, R(self.raw.m, 4), R(self.raw.scale, 5)])
        a = self.ac
        o["ac"] = [R(self.now - a["t0"], 0), R(a["X"] - a["sold"], 1), R(a["sold"] * a["arrive"] - a["cash"], 0) if a["sold"] else 0]
        if self.now % 30 == 0:
            o["bar"] = R(self.bars[-1], 1)
        if heavy:
            g, h, m = self.garch, self.hawkes, self.hmm
            o["H"] = dict(w=A(self.w, 3), r2=R(self.fit.get("r2", 0), 4), depth=R(self.fit["depth"], 1), kf=[R(self.level.steady_gain, 3), R(math.sqrt(self.level.q), 3), R(math.sqrt(self.level.r), 3)],
                          garch=[R(g.omega, 3), R(g.alpha, 3), R(g.beta, 3), R(g.half_life, 1), R(math.sqrt(g.long_run), 2)], fc=A(np.sqrt(g.forecast(self.var, 40)[::4]), 2),
                          hawkes=[A(h.mu, 3), A(h.alpha, 3), R(h.beta), R(h.branching, 3), R(self.fit.get("hawkes_mean"), 3), h.n], hmm=[A(m.mu, 2), A(np.sqrt(m.var), 2), A(m.A, 3)],
                          ofi=[R(self.ofi["beta"], 4), R(self.ofi["se"], 4), R(self.ofi["r2"], 3), R(self.ofi["r2_next"], 3)], osc=[A(self.ofi["x"], 0), A(self.ofi["y"], 1)],
                          kyle=[R(self.kyle["lam"], 4), R(self.kyle["se"], 4), R(self.kyle["r2"], 3), R(self.kyle["su"], 1)], ksc=[A(self.kyle["x"], 0), A(self.kyle["y"], 1)], k=R(self.k),
                          mc=dict(es=R(self.mc["es"]), var=R(self.mc["var"]), se=R(self.mc["se"]), hist=[int(v) for v in self.mc["hist"]], lo=R(self.mc["lo"], 1), hi=R(self.mc["hi"], 1),
                                  paths=[A(p, 1) for p in self.mc["paths"]], q=[A(p, 1) for p in self.mc["q"]]),
                          ac=dict(X=a["X"], hold=A(a["s"].hold, 1), cost=R(a["s"].cost, 0), sd=R(a["s"].sd, 0), kappa=R(a["s"].kappa * 60, 3)),
                          ms={k: R(v, 1) for k, v in self.ms.items()}, n=dict(self.n), log=[list(v) for v in list(self.log)[-14:]])
        return o


def play(tape, eng, until=None):
    """Feed a simulated session to the engine the way IBKR would: trades, then the quote they leave behind."""
    pb = (tape.pb[0], tape.pa[0])
    for i in range(tape.t.size):
        t = float(tape.t[i])
        if until and t > until:
            break
        k = tape.kind[i]
        if k <= 1:
            eng.trade(t, (pb[1] if k == 0 else pb[0]) * 0.01, tape.size[i] * 100)
        pb = (tape.pb[i], tape.pa[i])
        eng.quote(t, pb[0] * 0.01, tape.qb[i] * 100, pb[1] * 0.01, tape.qa[i] * 100)
        yield t
