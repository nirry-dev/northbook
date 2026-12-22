# Results on real data

Nothing here is shown to make money. The market maker lost on every recording, the forecast was seldom larger than the cost of trading on it, and no daily idea held up in both periods. What did hold up: waiting for a better moment saved 0.15 to 0.19 cents a share, and options cost 3.5 to 4.5 times as much to trade as shares.

54 claims: 9 hold, 9 are false and 36 are not settled.

A claim holds only if it held in every recording it was tested in, at least two of them, with less than one chance in a
thousand of luck in each. It is false if it was as clearly wrong in all of them. Everything else is not settled: luck
could explain it, or it held in one place and not in another. The rules and the tests were written in
`northbook/real/plan.py` before the days they were scored on. A first, looser pass over some of the same days counted a
claim as passed at one chance in twenty; its results are in the other files here. After the first scoring a review of the
app's code found three mistakes. They were put right and everything was scored again, which changed no verdict; `CORRECTED`
in the plan says what they were.

**The forecast, and waiting for a better moment.** 17 funds in four recordings.

| Claim | Result | |
|---|---|---|
| The 30-second forecast beats 'no change' | It explained 3.8% to 6.4% of the moves | Holds |
| Waiting up to a minute, until 70% of the shares at the best prices are on the same side as your order, saves money on an order you would place anyway | It saved 0.15 to 0.19 cents a share, for an average wait of 16 to 23 seconds. One order in four did better and one in seven worse | Holds |
| Waiting for the forecast to turn saves money too | 0.14 to 0.17 cents a share | Holds |
| Waiting for the forecast saves more than waiting for a forecast from another time of day | 0.14 to 0.17 cents a share more. The other forecasts saved nothing | Holds |
| Waiting for the forecast saves more than waiting for the book to lean | It saved 0.01 to 0.02 cents a share less, which luck could explain. So the app waits for the book | Not settled |
| The saving is also there at prices outside the exchange that was recorded | Too few trades there to tell | Not settled |
| The forecast also predicts prices outside the exchange that was recorded | It explained −1.1% to 0.3% of those moves, which luck could explain either way | Not settled |
| Trading the forecast pays when it is larger than the cost of trading | It was that large only 25 times, for 17 funds over 10 days. That is too seldom to tell | Not settled |
| Four signals together forecast better than the balance of the book alone | They explained 0.0 to 1.2 points less. The app now uses all four only while they are ahead | Not settled |
| That change made the forecast better | By 0.1 to 1.1 points, and beyond luck in two of the four recordings | Not settled |
| Order flow explains more than half of the move in the same ten seconds | 62% to 71% of it | Holds |
| Order flow says almost nothing about the next ten seconds | At most 0.2% of the move, with a limit of 2% | Holds |
| SPY's move in the last second predicts the next five seconds of the other funds | It explained −0.1% to 0.5% of the moves, beyond luck in one of the four recordings | Not settled |

**The other models.** 17 funds in the same recordings.

| Claim | Result | |
|---|---|---|
| The volatility model beats the plain average of the last half hour | It was about as good | Not settled |
| About 95% of 30-second moves stay inside the volatility band | 94% to 95% did, but on the older Nasdaq days the range is a little too wide to be sure | Not settled |
| Prices move more after a stress alarm than at other times | 1.7 to 4.9 times the day's average over the next five minutes, against about 1 at other times. Alarms are few, so only the national recording settles it | Not settled |
| Stress alarms pick rougher times than simply looking at the last minute | No sign of it. Both picked equally rough times | Not settled |
| The trade-burst model knows how busy the next second will be better than the average of the last five minutes | It was about as good | Not settled |
| The fair-value filter is closer to the mid price than the last trade is | 14% closer at the best national prices, and 8% further away on Nasdaq | Not settled |
| The fair value's 95% range holds the mid price about 95% of the time | 87% to 91% of the time | Not settled |
| The price-impact slope of the past hour says how far the next orders move the price | It explained 10% of the moves on Nasdaq in 2025 and nothing measurable elsewhere | Not settled |
| A half hour loses more than the worst-case line about 2.5% of the time | 1.6% to 2.3% of the time, but two or three days are too few to be sure | Not settled |
| About 95% of sales cost within two of the plan's margins of what it expects | 95% to 98% of them. What a large order itself does to the price can't be seen in a recording | Not settled |
| The range for the maker's edge holds what its later fills earn | 50% to 80% of the time, against the 95% it is built for | Not settled |

**The market maker.** 17 funds in the three recordings of a single exchange, where its place in the queue can be worked out.

| Claim | Result | |
|---|---|---|
| The default market maker earns more than its fees | It lost $605 to $4,241 a fund a day | False |
| Before fees, the default maker earns the spread it quotes | It lost $167 to $2,079 a fund a day | False |
| Market-maker settings that did best on the explored days beat the defaults | $437 to $3,407 a fund a day better, because they trade less | Holds |
| Those settings earn more than their fees | It lost $168 to $834 a fund a day | False |
| Standing down when stress is likely improves the maker | $4 to $106 a fund a day better, which luck could explain | Not settled |
| The stress rule helps the market maker more than the same pauses at other times | $4 to $37 a fund a day better, which luck could explain | Not settled |

**Daily ideas.** US shares, industries, Treasuries and currencies from 1929 to 2005, and the first study's funds since 2009, after costs.

| Claim | Result | |
|---|---|---|
| Funds and markets keep moving the way they have moved for 3 to 12 months | Its best version had a Sharpe ratio of 0.67 in 1929 to 2005 and 0.39 since 2009. Nothing is left once a trade costs 0.27%, which most did before 1975 | Not settled |
| Sectors that lagged for 1 to 10 days bounce back | Its best version had a Sharpe ratio of −1.79 in 1929 to 2005 and −1.12 since 2009 | False |
| Sectors that led for 6 to 12 months keep leading | Its best version had a Sharpe ratio of 0.27 in 1929 to 2005 and −0.04 since 2009 | Not settled |
| Leaving shares when the model sees stress adds return | Its best version had a Sharpe ratio of −0.04 in 1929 to 2005 and 0.58 since 2009 | Not settled |
| Holding fewer shares when volatility is high adds return | Its best version had a Sharpe ratio of −0.11 in 1929 to 2005 and 0.32 since 2009 | Not settled |
| Shares drift up around the end of the month | A Sharpe ratio of 0.52 in 1929 to 2005 and 0.00 since 2009. Nothing is left once a trade costs 0.19%, which most did before 1975 | Not settled |
| Leaving shares after a cluster of large moves adds return | Its best version had a Sharpe ratio of −0.08 in 1929 to 2005 and 0.45 since 2009 | Not settled |

**What options cost to trade.** SPY on 3 January and 5 February 2024, 31 other stocks and funds on 3 January 2024, and AAPL on 1 October 2026. For the contracts the app offers, one at a time.

| Claim | Result | |
|---|---|---|
| Practice orders charge at least the real spread on SPY options | Not at first: 2 of 12 choices really cost more on the first day. With new spreads, 3 of 24 contracts still did on the second. Wider ones now cover all 42 contracts of both days, and no third has been tested | False |
| Acting on a short signal costs more with SPY options than with the same exposure in shares | For all 42 contracts on two days, typically 3.5 to 3.8 times as much: $7.20 in and out against $2.14. For ten contracts it was 4.4 to 4.7 times | Holds |
| Practice orders charge at least the real spread on other stocks' options | For 44% of them in 2024 and 12% of AAPL's in 2026. Each stock now has its own | False |
| On other stocks too, acting on a short signal costs more with options than with shares | For 99.6% of them in 2024, typically 4.5 times as much, and for all of AAPL's in 2026 | Holds |
| The spreads measured in January 2024 still cover AAPL's options in October 2026 | For 3 of 24 contracts. AAPL now has the wider spreads of 2026 | False |

**Paper trades on live crypto prices.** Eight pairs on Kraken in two sessions, New York time: 22 December 2026, 01:20 to 08:20, and 09:48 to 11:48.

| Claim | Result | |
|---|---|---|
| More money waiting to buy than to sell in the ten best prices means the price rises over the next 5 seconds | It explained 2.1% to 2.7% of the moves | Not settled |
| Trading on that pressure pays before fees | Lost 0.005% to 0.009% on each of 8,489 and 2,079 paper trades | Not settled |
| Trading on that pressure pays after fees | Lost 1.605% to 1.609% on each of 8,489 and 2,079 paper trades | False |
| A Canadian-dollar price that has fallen behind its US-dollar price, against their ten-minute norm, catches up over the next 30 seconds | It explained 2.8% to 5.5% of the moves | Not settled |
| Trading that catch-up pays before fees | Lost 0.033% to 0.083% on each of 209 and 33 paper trades | Not settled |
| Trading that catch-up pays after fees | Lost 1.633% to 1.683% on each of 209 and 33 paper trades | False |

**Signals scraped from the web.** Readers of nine Wikipedia articles, and futures positions published by the CFTC, against next week's returns.

| Claim | Result | |
|---|---|---|
| US shares do worse in the week after more people read about recessions and crashes | 0.04% a week better after the signal, well within luck | Not settled |
| US shares do worse in the week after more people read about the stock market | 0.14% a week worse after the signal, well within luck | Not settled |
| US shares do better while asset managers hold unusually many S&P 500 futures | 0.07% a week worse after the signal, well within luck | Not settled |
| US shares do worse while hedge funds hold unusually many S&P 500 futures | 0.11% a week better after the signal, well within luck | Not settled |
| The Canadian dollar, euro and yen do worse while hedge funds hold unusually many of them | 0.04% a week worse after the signal, well within luck | Not settled |
| 10-year Treasuries do worse while hedge funds hold unusually many of their futures | 0.09% a week worse after the signal, well within luck | Not settled |
