import numpy as np, pandas as pd
from pandas.tseries.holiday import (AbstractHolidayCalendar, Holiday, nearest_workday, sunday_to_monday, USMartinLutherKingJr, USPresidentsDay, GoodFriday, USMemorialDay, USLaborDay, USThanksgivingDay)
from verify import compute
d = compute(); o, c, dates, sym, rf = d["o"], d["c"], d["dates"], d["symbols"], d["rf"]
class N(AbstractHolidayCalendar):
    rules = [Holiday("NY", month=1, day=1, observance=sunday_to_monday), USMartinLutherKingJr, USPresidentsDay, GoodFriday, USMemorialDay,
             Holiday("J", month=6, day=19, start_date="2022-01-01", observance=nearest_workday), Holiday("I", month=7, day=4, observance=nearest_workday), USLaborDay, USThanksgivingDay, Holiday("X", month=12, day=25, observance=nearest_workday)]
exp = pd.bdate_range(dates[0], dates[-1]).difference(N().holidays(dates[0], dates[-1]))
D = pd.DatetimeIndex(dates)
print("expected but missing", [str(x.date()) for x in exp.difference(D)]); print("present but a holiday", [str(x.date()) for x in D.difference(exp)])
r = c[1:] / c[:-1] - 1; g = o[1:] / c[:-1] - 1; i = c / o - 1
print("ten largest c2c:"); 
for k in np.argsort(-np.abs(r), axis=None)[:14]:
    t, j = np.unravel_index(k, r.shape); print(" ", dates[t+1], sym[j], f"{r[t,j]:+.4f} next {r[t+1,j] if t+1<len(r) else 0:+.4f} SPY {r[t,0]:+.4f}")
print("near-split c2c:", [(str(dates[t+1]), sym[j], round(r[t,j],3)) for t, j in zip(*np.where((r < -.28) | (r > .4)))])
rev = np.abs(r[:-1] + r[1:]) < 0.15 * np.abs(r[:-1]); big = np.abs(r[:-1]) > .08
print("reversals >8% undone next day:", [(str(dates[t+1]), sym[j], round(r[t,j],3), round(r[t+1,j],3)) for t, j in zip(*np.where(rev & big))])
print("idiosyncratic reversals: residual to SPY >6% and undone:")
e = r - r[:, :1]
for t, j in zip(*np.where((np.abs(e[:-1]) > .05) & (np.abs(e[:-1] + e[1:]) < .3 * np.abs(e[:-1])))): print("  ", dates[t+1], sym[j], round(r[t,j],3), round(r[t+1,j],3), "SPY", round(r[t,0],3), round(r[t+1,0],3))
print("largest gaps C>O:"); 
for k in np.argsort(-np.abs(g), axis=None)[:8]:
    t, j = np.unravel_index(k, g.shape); print("  ", dates[t+1], sym[j], f"gap {g[t,j]:+.4f} then intraday {i[t+1,j]:+.4f}")
print("largest O>C:");
for k in np.argsort(-np.abs(i), axis=None)[:8]:
    t, j = np.unravel_index(k, i.shape); print("  ", dates[t], sym[j], f"gap {o[t,j]/c[t-1,j]-1:+.4f} intraday {i[t,j]:+.4f}")
print("suspect opens (|gap|>3%, >80% undone intraday, SPY gap <1%):")
for t, j in zip(*np.where((np.abs(g) > .03) & (np.abs(g + i[1:]) < .2 * np.abs(g)) & (np.abs(g[:, :1]) < .01))): print("  ", dates[t+1], sym[j], f"{g[t,j]:+.3f} {i[t+1,j]:+.3f}")
yr = dates.astype("datetime64[Y]").astype(int) + 1970
print("open == prior close share by symbol", {s: round(float((np.abs(g[:, j]) < 1e-9).mean()), 3) for j, s in enumerate(sym)})
print("open==close share", {s: round(float((np.abs(i[:, j]) < 1e-9).mean()), 3) for j, s in enumerate(sym)})
print("zero c2c", {s: round(float((r[:, j] == 0).mean()), 3) for j, s in enumerate(sym)})
print("opens equal prev close by year (all)", {int(y): round(float((np.abs(g[yr[1:]==y]) < 1e-9).mean()), 3) for y in np.unique(yr)})
print("rf*252 by year", {int(y): round(float(rf[yr==y].mean()*252), 4) for y in np.unique(yr)}, "neg days", int((rf<0).sum()))
print("ann vol c2c", {s: round(float(r[:, j].std()*252**.5), 3) for j, s in enumerate(sym)})
