# Results on real data

Each claim and what would count as passing was written in `northbook/real/plan.py` before its data was opened.

**The forecast at the best prices in the country.** 17 funds, the best quotes and all trades of every US exchange, 1 and 2 July 2026. Trades reported far from the market's price upset the forecast, so the app now leaves them out. On the same days it then explains 5.0% of the moves, between 4.4% and 5.5%. That was measured after the test, so it doesn't count.

| Claim | Result | |
|---|---|---|
| The 30-second forecast beats 'no change' on real quotes | No. Following it would have been 7.8% worse than expecting no change | Failed |
| Trading the forecast pays when it is larger than the cost of trading | 2.6 cents a share lost on each of 67 trades | Failed |
| Waiting up to a minute for the forecast to turn saves money on an order you would place anyway | It saved 0.15 cents a share on 22,304 orders, between 0.13 and 0.16, for a wait of 11 seconds | Passed |
| Order flow at the best quotes explains most of the price move in the same 10 seconds | Typically 73% of it, by day | Passed |
| Order flow says almost nothing about the next 10 seconds | Typically 0.2% to 0.7% of it, by day | Passed |
| SPY's move in the last second predicts the next five seconds of the other funds | It explains 0.2% of the moves, between 0.1% and 0.2% | Passed |

**The desk's models on recorded US quotes.** 17 funds, every quote and trade on the IEX exchange, 17, 18 and 21 December 2026.

| Claim | Result | |
|---|---|---|
| The 30-second forecast beats 'no change' on real quotes | It explains 3.2% of the moves, between 2.4% and 4.1% | Passed |
| Trading the forecast pays when it is larger than the cost of trading | 2.6 cents a share lost on each of 28 trades | Failed |
| Waiting up to a minute for the forecast to turn saves money on an order you would place anyway | It saved 0.12 cents a share on 33,456 orders, between 0.10 and 0.13, for a wait of 18 seconds | Passed |
| The forecast also predicts prices outside IEX | It explains 0.6% of the moves, between −0.7% and 1.6% | Failed |
| The saving from waiting is there at prices outside IEX too | Nothing that can be measured on 1,365 orders: between 0.07 cents a share lost and 0.07 saved | Failed |
| Order flow at the best quotes explains most of the price move in the same 10 seconds | Typically 69% to 74% of it, by day | Passed |
| Order flow says almost nothing about the next 10 seconds | Typically 0.2% to 0.5% of it, by day | Passed |
| SPY's move in the last second predicts the next five seconds of the other funds | No. Following it would have been 0.1% worse than expecting no change | Failed |
| The default market maker earns more than its fees | It lost $604 a fund a day, between −$724 and −$496 | Failed |
| Before fees, the default maker earns the spread it quotes | It lost $166 a fund a day, between −$231 and −$105 | Failed |
| Standing down when stress is likely improves the maker | A difference of $7 a fund a day, between $1 and $14 | Passed |
| Market-maker settings that did best on the explored days beat the defaults | A difference of $435 a fund a day, between $355 and $524 | Passed |
| Those settings earn more than their fees (risk aversion 0.1, 1 lot) | It lost $169 a fund a day, between −$207 and −$136 | Failed |

**The same models on Nasdaq, where quotes keep up with the market.** 17 funds, best prices and trades rebuilt from every order on Nasdaq, 10, 11 and 12 December 2025.

| Claim | Result | |
|---|---|---|
| The 30-second forecast beats 'no change' on real quotes | It explains 3.3% of the moves, between 2.4% and 4.4% | Passed |
| Trading the forecast pays when it is larger than the cost of trading | 3.0 cents a share lost on each of 84 trades | Failed |
| Waiting up to a minute for the forecast to turn saves money on an order you would place anyway | It saved 0.13 cents a share on 33,456 orders, between 0.12 and 0.14, for a wait of 14 seconds | Passed |
| The forecast also predicts the national midpoint | No. Following it would have been 1.6% worse than expecting no change | Failed |
| The saving from waiting is there at the national midpoint too | Nothing that can be measured on 2,231 orders: between 0.11 cents a share lost and 0.01 saved | Failed |
| Order flow at the best quotes explains most of the price move in the same 10 seconds | Typically 81% to 82% of it, by day | Passed |
| Order flow says almost nothing about the next 10 seconds | Typically 0.2% of it, by day | Passed |
| SPY's move in the last second predicts the next five seconds of the other funds | It explains 0.4% of the moves, between 0.1% and 0.6% | Passed |
| The default market maker earns more than its fees | It lost $4,287 a fund a day, between −$4,965 and −$3,669 | Failed |
| Before fees, the default maker earns the spread it quotes | It lost $2,114 a fund a day, between −$2,546 and −$1,726 | Failed |
| Standing down when stress is likely improves the maker | A difference of $91 a fund a day, between $39 and $151 | Passed |
| Market-maker settings that did best on the explored days beat the defaults | A difference of $3,429 a fund a day, between $2,917 and $3,983 | Passed |
| Those settings earn more than their fees (risk aversion 0.1, 1 lot) | It lost $857 a fund a day, between −$990 and −$735 | Failed |

**What SPY options really cost to trade.** The best quotes of every US options exchange on one day, 5 February 2024: 18 calls and puts for the 12 choices the app offers. The app's practice orders have charged SPY options what this day showed since.

| Claim | Result | |
|---|---|---|
| Practice orders charge at least the real spread on SPY options | For 10 of 12 choices. At worst they charged 22 cents where the real spread was 28 cents, but for 12 of 18 contracts more than twice the real one | Failed |
| Acting on a short signal costs more with SPY options than with the same exposure in shares | For 12 of 12 choices, and typically 3.8 times as much: $7.20 in and out against $2.15 | Passed |

**What options on other stocks cost to trade.** Quotes sampled by ORATS for 744 calls and puts on 31 stocks and funds near the close of 3 January 2024, and for AAPL's all through 1 October 2026. ORATS does not say which exchanges they cover, but SPY's agree with the national best quotes above. The app's practice orders now charge what those days showed, and for AAPL the wider of the two, which the plan had not foreseen.

| Claim | Result | |
|---|---|---|
| Practice orders charge at least the real spread on other stocks' options | For 44% of them. The typical real spread was 10 cents, 2.8% of the price | Failed |
| On other stocks too, acting on a short signal costs more with options than with shares | For 99.6% of them, and typically 4.5 times as much: $12.20 in and out against $2.26 | Passed |
| The spreads measured in January 2024 still cover AAPL's options in October 2026 | For 3 of 24 contracts. AAPL's typical spread was 30 cents, 3.0% of the price, against 1.1% in 2024 | Failed |

**Paper trades on live crypto prices.** Eight pairs on Kraken, 01:20 to 08:22 New York time on 22 December 2026.

| Claim | Result | |
|---|---|---|
| More money waiting to buy than to sell in the ten best prices means the price rises over the next 5 seconds | It explains 2.7% of the moves, between 2.3% and 3.1% | Passed |
| Trading on that pressure pays before fees | 0.005% lost on each of 8,489 paper trades | Failed |
| Trading on that pressure pays after fees | 1.605% lost on each of 8,489 paper trades | Failed |
| A Canadian-dollar price that has fallen behind its US-dollar price, against their ten-minute norm, catches up over the next 30 seconds | It explains 5.4% of the moves, between 0.3% and 10.9% | Passed |
| Trading that catch-up pays before fees | 0.033% lost on each of 209 paper trades | Failed |
| Trading that catch-up pays after fees | 1.633% lost on each of 209 paper trades | Failed |

**Daily ideas on prices from before the first study.** US shares, industries, Treasuries and currencies, 1929 to 2005, after costs of 0.03% a trade. Trading cost many times that before 1975, so this tests the ideas and not what anyone earned.

| Claim | Result | |
|---|---|---|
| Funds and markets keep moving the way they have moved for 3 to 12 months | 6 of 6 versions passed. Best Sharpe 0.67, against 0.39 since 2009 | Passed |
| Sectors that lagged for 1 to 10 days bounce back | 0 of 3 versions passed. Best Sharpe −1.79, against −1.12 since 2009 | Failed |
| Sectors that led for 6 to 12 months keep leading | 0 of 2 versions passed. Best Sharpe 0.27, against −0.04 since 2009 | Failed |
| Leaving shares when the model sees stress adds return | 0 of 3 versions passed. Best Sharpe −0.04, against 0.58 since 2009 | Failed |
| Holding fewer shares when volatility is high adds return | 0 of 2 versions passed. Best Sharpe −0.11, against 0.32 since 2009 | Failed |
| Shares drift up around the end of the month | Sharpe 0.52, against 0.00 since 2009 | Passed |
| Leaving shares after a cluster of large moves adds return | 0 of 2 versions passed. Best Sharpe −0.08, against 0.45 since 2009 | Failed |

**Signals scraped from the web.** Readers of nine Wikipedia articles since 2015, and futures positions published by the CFTC since 2006, against next week's returns.

| Claim | Result | |
|---|---|---|
| US shares do worse in the week after more people read about recessions and crashes | 0.04% a week better after the signal, well within luck | Failed |
| US shares do worse in the week after more people read about the stock market | 0.14% a week worse after the signal, well within luck | Failed |
| US shares do better while asset managers hold unusually many S&P 500 futures | 0.07% a week worse after the signal, well within luck | Failed |
| US shares do worse while hedge funds hold unusually many S&P 500 futures | 0.11% a week better after the signal, well within luck | Failed |
| The Canadian dollar, euro and yen do worse while hedge funds hold unusually many of them | 0.04% a week worse after the signal, well within luck | Failed |
| 10-year Treasuries do worse while hedge funds hold unusually many of their futures | 0.09% a week worse after the signal, well within luck | Failed |
