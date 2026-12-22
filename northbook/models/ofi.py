"""8. Order-flow imbalance (Cont, Kukanov, Stoikov).   dP_t = b OFI_t + e_t

The equation is contemporaneous: OFI explains the move happening in the same
interval. It is not a forecast, so `study` reports both the same-interval fit
and the fit to the next interval, which is the only one a trader could use.
"""
import numpy as np
from numba import njit
from .kyle import newey_west


@njit(cache=True)
def events(pb, qb, pa, qa):
    """Signed change in supply and demand at the best quotes for each book update."""
    n = pb.size
    e = np.zeros(n)
    for i in range(1, n):
        v = 0.0
        if pb[i] >= pb[i - 1]:
            v += qb[i]
        if pb[i] <= pb[i - 1]:
            v -= qb[i - 1]
        if pa[i] <= pa[i - 1]:
            v -= qa[i]
        if pa[i] >= pa[i - 1]:
            v += qa[i - 1]
        e[i] = v
    return e


def study(ofi, dp):
    """Slope, s.e. and R2 for the same interval and for the next one."""
    b0, s0, a0, r0 = newey_west(ofi, dp)
    b1, s1, _, r1 = newey_west(ofi[:-1], dp[1:])
    return dict(beta=b0, se=s0, alpha=a0, r2=r0, beta_next=b1, se_next=s1, r2_next=r1)
