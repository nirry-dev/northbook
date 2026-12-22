"""What each test on real data claims and what would count as passing, fixed before the test data was opened.

The digest of this file is stored with every result, so a later change shows.
"""
import hashlib
import json

EXPLORE = ("20261214", "20261215", "20261216")          # looked at freely
HELD = ("20261217", "20261218", "20261221")             # opened once, after this file was committed
FUNDS = ("EFA", "EWA", "EEM", "IEF", "LQD", "TLT", "XLE", "XLB", "XLF", "XLP", "XLU", "SLV", "EWC", "DBC", "XLY", "XLV", "IWM")
WARM = 3700                                             # seconds after 9:30 before anything is scored

TICKS = dict(
    data="IEX's own quotes and trades (HIST TOPS), 9:30 to 16:00. Funds are those whose IEX spread was two cents or less in over 90% of seconds on every explored day.",
    why_funds="On the other names IEX's best quotes are often far from the market's, so their mid price is not a price.",
    blocks="Half-hour blocks shared by all funds, resampled 5,000 times. A bound is the lowest or highest 5%.",
    tests=dict(
        skill=dict(claim="The 30-second forecast beats 'no change' on real quotes",
                   measure="R-squared against zero change, averaged over fund-days", passes="lower bound above 0"),
        pays=dict(claim="Trading the forecast pays when it is larger than the cost of trading",
                  measure="Every second with no trade on: if the forecast is larger than the spread plus fees both ways, trade 100 shares at the quote and leave 30 seconds later at the quote",
                  passes="at least 30 trades, and a mean result after costs with a lower bound above 0"),
        timing=dict(claim="Waiting up to a minute for the forecast to turn saves money on an order you would place anyway",
                    measure="A buy and a sell planned at every minute, sent when the forecast says the price will move against them by 0.1 cents or more, or when the minute is up, "
                            "against sending at once. Both reach the market one second later and pay the quote.",
                    passes="lower bound of the mean saving above 0",
                    added="On 22 December 2026 at 01:30 New York time, after seeing it work on the explored days and before any result from the held-back ones"),
        skill_mid=dict(claim="The forecast also predicts prices outside IEX",
                       measure="The skill measure again, on the move between trades at the midpoint of the best national quotes: the first one within 5 seconds of the forecast, and of 30 seconds later",
                       why="IEX's quote can lag the wider market, and a forecast of IEX catching up is worth nothing to someone who sees every exchange. IEX fills hidden orders at the national midpoint, "
                           "at prices that end in half a cent, so those trades show where the wider market was.",
                       passes="lower bound above 0", added="22 December 2026 at 01:38, after seeing on the explored days that most of the skill and the saving vanish at midpoint trades"),
        timing_mid=dict(claim="The saving from waiting is there at prices outside IEX too",
                        measure="The timing measure for orders that waited, from the first national midpoint trade within 5 seconds of each moment", passes="lower bound of the mean saving above 0",
                        added="With skill_mid"),
        maker=dict(claim="The default market maker earns more than its fees", measure="Net result per fund-day of the desk's default maker", passes="lower bound of the mean above 0"),
        maker_gross=dict(claim="Before fees, the default maker earns the spread it quotes", measure="The same with fees added back", passes="lower bound of the mean above 0"),
        stress=dict(claim="Standing down when stress is likely improves the maker", measure="Net result with the rule less net result without it", passes="lower bound of the mean above 0"),
        flow_now=dict(claim="Order flow at the best quotes explains most of the price move in the same 10 seconds", measure="R-squared by fund and day", passes="above 0.5 on more than half of the funds on every held-back day"),
        flow_next=dict(claim="Order flow says almost nothing about the next 10 seconds", measure="R-squared by fund and day", passes="below 0.02 on more than half of the funds on every held-back day"),
        lead=dict(claim="SPY's move in the last second predicts the next five seconds of the other funds", measure="Slope fitted on the explored days, R-squared on the held-back ones, averaged over fund-days", passes="lower bound above 0"),
        tuned=dict(claim="Market-maker settings that did best on the explored days beat the defaults", measure="Net result less the default maker's, per fund-day", passes="lower bound of the mean above 0"),
        tuned_pays=dict(claim="Those settings earn more than their fees", measure="Net result per fund-day", passes="lower bound of the mean above 0"),
    ),
    tuned_grid=[dict(gamma=g, lots=n) for g in (0.003, 0.01, 0.03, 0.1) for n in (1, 3)],
    tuned_pick=dict(gamma=0.1, lots=1),                 # best of the eight on the explored days: it lost US$183 a fund-day, the default US$792
    fees="IBKR Canada tiered: US$0.0065 a share to take liquidity, as in the desktop app, plus the fees on sales",
)

NASDAQ = dict(
    explore=("20251208", "20251209"), held=("20251210", "20251211", "20251212"),
    days=("20251208", "20251209", "20251210", "20251211", "20251212"),
    data="Every order on Nasdaq's own exchange (its TotalView-ITCH sample files), 9:30 to 16:00, the same 17 funds. 8 to 12 December 2025 is the only complete week that Nasdaq keeps online.",
    why="On the explored IEX days the forecast's skill and the saving from waiting almost vanished at national midpoint trades, so they may only show IEX's quote catching up. "
        "Nasdaq handles several times IEX's trading and its quote is at the national best price more often, which makes this the fairer test.",
    tests="The measures and pass marks of TICKS, on Nasdaq's quotes and trades, with SPY's slopes fitted on the explored days. The market-maker settings are the ones picked on IEX.",
    decides="The app keeps its option to wait up to a minute only if the saving passes on the held-back days both at Nasdaq's quotes and at national midpoint trades.",
    added="22 December 2026 at 01:45 New York time, before any of these files was read",
)

NBBO = dict(
    days=("20260701", "20260702"),
    data="The best national prices and every ordinary trade in the US (NYSE's Daily TAQ sample days), 9:30 to 16:00, the same 17 funds and SPY.",
    why="On Nasdaq's 8 December the forecast explained 5% of the moves of Nasdaq's own quote and nothing between national midpoint trades. One exchange's quote can step away and snap back while "
        "the national price stands still, and an order routed to the best exchange never earns that. This test is at the prices such an order gets.",
    tests=("skill", "pays", "timing", "flow_now", "flow_next", "lead"),
    rule="Measures and pass marks are those of TICKS, with SPY's slopes fitted on Nasdaq's two explored days. Nothing is fitted or looked at on these days before the one scoring run.",
    left_out="The market maker, which needs the trades of the exchange it quotes on.",
    decides="The app keeps its option to wait up to a minute only if the saving passes here. This replaces the rule in NASDAQ.",
    added="22 December 2026 at 01:55 New York time. Of the days in NASDAQ only 8 December had been scored, and of these files only the first lines had been read.",
)

OLD = dict(
    data="Ken French's daily US market factor and ten industry portfolios from July 1926, Treasury yields from the Federal Reserve from 1962 and its exchange rates "
         "from 1971, all to 31 May 2005. The first study's prices begin the next day, so none of its ideas has seen these years.",
    ideas=("T63G", "T63S", "T126G", "T126S", "T252G", "T252S", "R1", "R5", "R10", "S126", "S252", "G30", "G50", "G70", "VG", "VS", "M1", "H80", "H90"),
    left_out="Pairs, overnight, order flow, ridge and Bayes blend need prices or volumes that do not exist for these years.",
    timing="Decide at the close, trade at the next close, earn from there. The first study traded at the next open, but these files hold closing returns only.",
    same="Parameters, yearly refits, the 1% no-trade band and the market hedge are those of northbook/lab/daily.py.",
    trend="The market, ten industries, the 2, 5 and 10-year Treasury (repriced from its yield) and the Canadian dollar, pound, yen and franc (without interest), each from the day it exists.",
    cost="3 basis points of every dollar traded, about what the first study charged. Real costs before 1975 were many times that.",
    passes="Newey-West t-statistic above 2.8 after costs and the hedge, which luck would give the best of 19 ideas about 1 time in 20, and a positive result in at least two of three equal eras",
    known="Published studies found trend, turn-of-month and volatility effects in data that overlap these years. A pass checks an old finding. It is not a discovery.",
)

OPTIONS = dict(
    day="20240205",
    data="The best bid and ask of all US options exchanges for every SPY option at the start of each minute, 9:45 to 15:55 on 5 February 2024 (a Nasdaq Smart Options sample)",
    contracts="The twelve the app offers: the expiry nearest to 7, 30, 60 and 90 days, and the strike nearest to the money or 2% to either side of it, a call for a buy and a put for a sell, where the sample has the put",
    check="Calls and puts at the strikes nearest the money must agree on one SPY price, to within 0.05% in the median minute, and that price must move from open to close as SPY did",
    changed="22 December 2026 at 02:03: a first run found no puts, because the sample has them for only 14 of 37 expiries, in two files I had not taken. So SPY's price now comes from the expiry nearest 30 days, less interest at the Treasury bill rate, instead of from options expiring that day. That run had printed the spreads of a few calls far from the money, and no result of either test",
    tests=dict(
        practice=dict(claim="Practice orders charge at least the real spread on SPY options", measure="The app's assumption, a spread of 2% of the price and at least 2 cents, against the median real spread of each contract",
                      passes="at least the real spread for all twelve"),
        dearer=dict(claim="Acting on a short signal costs more with SPY options than with the same exposure in shares",
                    measure="Getting in and out of one contract, spread and IBKR Canada's fees, against buying and selling delta times 100 shares at a one-cent spread and share fees, in the median minute",
                    passes="for all twelve"),
    ),
    decides="If the practice test fails, or the assumption is more than twice the real spread for most contracts, the app's assumption for SPY changes to the measured one.",
    added="22 December 2026 at 01:59 New York time, before any option price had been looked at, apart from a few messages printed to work out the format",
)

STOCK_OPTIONS = dict(
    data="Two free samples from ORATS: the best bid and ask of every US stock option 14 minutes before the close on 3 January 2024, and of AAPL's options every minute of 1 October 2026",
    symbols="The 31 symbols other than SPY whose recorded days the app can replay, those of them that have options in the sample",
    contracts="The twelve choices the app offers, each as a call and as a put: the expiry nearest to 7, 30, 60 and 90 days, and the listed strike nearest to the money or 2% to either side of it. "
              "Contracts without a bid are left out and counted",
    tests=dict(
        others=dict(claim="Practice orders charge at least the real spread on other stocks' options", measure="The app's assumption, 2% of the price and at least 2 cents, against the real spread",
                    passes="at least the real spread for 90% of the contracts"),
        others_dearer=dict(claim="On other stocks too, acting on a short signal costs more with options than with shares",
                           measure="Getting in and out of one contract, spread and IBKR Canada's fees, against buying and selling delta times 100 shares at a spread of 1 cent or 0.02% of the price, whichever is more, and share fees",
                           passes="for 90% of the contracts"),
        still=dict(claim="The spreads measured in January 2024 still cover AAPL's options in October 2026", measure="The new assumption for AAPL against the real spread in the median minute, 9:45 to 15:55",
                   passes="at least the real spread for 90% of the contracts"),
    ),
    decides="If the first test fails, each of the 31 gets its own assumption: the share of the price, in whole percents, that covers 90% of its contracts, and at least the smallest spread seen. "
            "Any other stock gets the share that covers 90% of the contracts of all 31. If the third fails, the app says that these costs may be too low.",
    changed="22 December 2026 at 03:09, after the results: ORATS does not say whether its quotes are the best across all exchanges. SPY's agree with the national best quotes in the sample above. "
            "AAPL's assumption takes the wider of its two days, which this plan did not foresee",
    added="22 December 2026 at 03:05 New York time, before either file was downloaded. I knew the first file's column names and nothing of its numbers",
)

CRYPTO = dict(
    data="Kraken's public order books and trades, live and without an account. The slopes were fitted on 00:38 to 01:18 New York time on 22 December 2026 and stay fixed.",
    pressure=dict(claim="More money waiting to buy than to sell in the ten best prices means the price rises over the next 5 seconds",
                  seconds=5, slopes={"BTC/USD": 1.481, "ETH/USD": 0.3049, "SOL/USD": 2.2378, "XRP/USD": 0.429}),
    catch_up=dict(claim="A Canadian-dollar price that has fallen behind its US-dollar price, against their ten-minute norm, catches up over the next 30 seconds",
                  seconds=30, slopes={"BTC/CAD": 0.2315, "ETH/CAD": 0.3513, "SOL/CAD": 1.1924, "XRP/CAD": 0.5936}),
    trade="With no trade open in a pair, when the forecast is larger than the spread: US$1,000 at what the book offers one second later, closed the same way after the forecast's time is up. Each order is written down before it fills.",
    fees="Kraken's first tier for a market order, 0.80% of each trade",
    tests=dict(skill="R-squared of each forecast against no change, averaged over its four pairs: lower bound above 0",
               before_fees="Mean result of its trades after the spread, before fees: at least 30 trades and a lower bound above 0",
               after_fees="The same after fees"),
    blocks="Half-hour blocks shared by all pairs, resampled 5,000 times. A bound is the lowest or highest 5%.",
    size=1000, fee=80.0,
)

OTHER = dict(
    data="Daily readers of Wikipedia articles since July 2015 and futures positions published by the CFTC since June 2006, against Ken French's US market factor (to 31 October 2026), "
         "the Federal Reserve's exchange rates and a 10-year Treasury repriced from its yield.",
    tests=dict(
        worry=dict(claim="US shares do worse in the week after more people read about recessions and crashes", sign=-1, asset="shares",
                   pages=["Recession", "Stock_market_crash", "Bear_market", "Financial_crisis", "Unemployment"]),
        interest=dict(claim="US shares do worse in the week after more people read about the stock market", sign=-1, asset="shares",
                      pages=["Stock_market", "S&P_500", "Dow_Jones_Industrial_Average", "Investment"]),
        managers=dict(claim="US shares do better while asset managers hold unusually many S&P 500 futures", sign=1, asset="shares", who="asset_mgr", market="S&P 500 e-mini"),
        funds=dict(claim="US shares do worse while hedge funds hold unusually many S&P 500 futures", sign=-1, asset="shares", who="lev_money", market="S&P 500 e-mini"),
        funds_fx=dict(claim="The Canadian dollar, euro and yen do worse while hedge funds hold unusually many of them", sign=-1, asset="currencies", who="lev_money"),
        funds_bonds=dict(claim="10-year Treasuries do worse while hedge funds hold unusually many of their futures", sign=-1, asset="bonds", who="lev_money", market="10-year Treasury note"),
    ),
    signal="Readers: the last week's total is above the average of the three weeks before it. Positions: long less short, as a share of open interest, is above its median of the past three years.",
    timing="Weeks run from Monday's close to the next Monday's close. A week's readers are counted to Sunday. Positions are Tuesday's, published on Friday and used on the Monday after.",
    left_out="Weeks when a government shutdown delayed the CFTC's reports: October 2013, 22 December 2018 to 8 March 2019, and 1 October 2025 to 31 January 2026.",
    passes="Mean return after a signal less the mean return without one has the claimed sign and a Newey-West t-statistic above 2.4, which luck would give one of six ideas about 1 time in 20",
)


def digest():
    return hashlib.sha256(json.dumps([EXPLORE, HELD, FUNDS, WARM, TICKS, NASDAQ, NBBO, OLD, OPTIONS, STOCK_OPTIONS, CRYPTO, OTHER], sort_keys=True).encode()).hexdigest()[:12]
