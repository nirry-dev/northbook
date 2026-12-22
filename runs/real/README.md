# Results on real data

Each claim and what would count as passing was written in `northbook/real/plan.py` before its data was opened.

**Daily ideas on prices from before the first study.** US shares, industries, Treasuries and currencies, 1929 to 2005, after costs of 0.03% a trade.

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
