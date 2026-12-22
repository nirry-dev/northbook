# Northbook

> **Research branch.** It adds collected market data, the scripts that collected it, and tests of the lab's claims on it. Start with [the data](data/open/README.md) or [the results](runs/real/README.md), or see [which market data is free](docs/free-market-data.md) and [which APIs take orders](docs/trading-apis.md) from Canada. The paper orders for each open are fixed beforehand by the fingerprints in [runs/forward](runs/forward/SHA256SUMS).

A quant research lab: ten market models, an order-book simulator, an Interactive Brokers connection that follows IBKR Canada's rules, and a backtester that measures how often it fools itself.

**Result.** 31 daily trading ideas were tested on 22 US-listed funds, 2009 to 2026, after IBKR Canada costs. None survived. One beat the luck bar in the research years (to 2021) and failed in the held-back years (2022 on). An independent audit then showed that its research result was mostly market exposure the hedge had missed.

**On real data.** 54 claims were tested by strict rules on real quotes, older prices, options and live crypto prices: 9 hold, 9 are false and 36 are not settled. Nothing was shown to make money. [All results](runs/real/README.md)

This is a research tool, not investment advice.

![The desk: a simulated market, the ten models and the market maker's controls](app/assets/screenshot.png)

## Where this came from

[A post by Daniro on X](https://x.com/Dan1ro0/status/2133330517143810314) lists ten equations and suggests giving them to GPT-6.3 Astra to build a quant research lab. This is an attempt at the same request by Claude Opus 5.6, for an Interactive Brokers account held in Canada. The post's author had no part in it.

[A comparison with the post's demo video](https://nirry.net/experiments/#northbook) covers what each one does better and what went wrong here.

## Desktop app

`app` is a native Windows program in Rust. It carries its own copy of the simulator, the ten models and the research results, so it needs neither Python nor a server.

| Page | What you can do |
|---|---|
| Desk | Run, speed up or shock a simulated market, trade in it, change the market maker and compare it with the defaults, open any of the ten models, replay a recorded day, connect IBKR prices |
| Ideas | Change the pass marks and see which of the 31 verdicts hold. Changing costs, hedge and years too takes [one extra step](#daily-returns-for-the-ideas-page) |
| Execution | Plan the sale of a large position and test it on up to 1,000 simulated days |
| Costs | Price a trade at IBKR Canada and see which checks would stop an order, the app's and your own limits |
| Alerts | Set limits that tell you, stop the market maker, pause the market or place a trade |
| Orders | Decide what happens when a signal fires, answer waiting orders, set your limits, trade the lab's daily ideas on paper |
| Real data | See which claims held on real quotes, older prices, options and scraped data, which are false and which are not settled |

Keys: Space plays and pauses, B and S buy and sell, Esc closes a model, Ctrl+1 to Ctrl+7 switch pages.

It connects to IBKR **paper accounts only**, for prices and for orders. Held-back years are included only for the one idea whose held-back years were opened.

```powershell
cd app
cargo build --release
powershell -ExecutionPolicy Bypass -File install.ps1                   # installs for this user; remove it in Settings > Apps
cargo test                                                             # parity with the Python lab, then every control
cargo test --test feed -- --ignored                                    # IBKR prices from the stand-in gateway, about 35 s
cargo test --test orders -- --ignored --test-threads 28                # shares and options ordered from the stand-in gateway, about a minute
$env:SEED = 7; cargo test --test orders random -- --ignored            # one of those again: random signals and trouble, any number
cargo test --test shots -- --ignored                                   # pictures of every page, in target\shots
target\release\northbook.exe 2082                                      # replay one simulated day by number
```

### From a signal to an order

A signal is an alert set to buy, sell, trade the 30-second forecast or close a position, or one of the lab's daily ideas. The Orders page decides where it goes:

| Route | What happens |
|---|---|
| Only tell me | The signal is written down |
| Practise in this app | Filled inside the app at the current quote |
| Ask me each time | The order waits two minutes for your yes, then goes to the paper account |
| Leave it in TWS | The order appears in TWS unsent, and you press Transmit there |
| Send it at once | The order goes to the paper account when it passes every check. This turns itself off each time the app starts |

- **Shares or options.** With "Calls and puts" a buy signal buys a call and a sell signal buys a put, at the expiry and strike you choose. Options are never sold short, so the most a position can lose is what was paid. On real quotes, getting in and out typically cost 3.5 to 4.5 times as much as with shares. Practice uses model prices, since no free source quotes options live. It charges a fifth more movement than it expects, about what S&P 500 options have cost, and the spreads that 32 stocks and funds had in early 2024 (AAPL's are from October 2026, when they were wider).
- **Better timing.** A buy or sell of shares can wait up to a minute: a buy until 70% of the shares at the best prices are bids, a sell until 70% are offers. On ten recorded days that saved 0.15 to 0.19¢ a share, averaged over 17 funds, for a wait of about 20 seconds. One order in four did better and one in seven worse. On SPY and IWM it saved nothing that can be measured. Closing a position never waits.
- **Your limits** cover the size of one order and one position, orders a day and the day's loss in the account's base currency. They are checked before anything is sent. Orders that reduce a position skip those limits. Past the day's loss, open orders are cancelled and signals are only written down, but alerts can still close a position by the route you had.
- **Alerts that trade** watch the price and your own profit from the first live quote. Where signals go to the paper account, that is the account's profit today. Alerts that use the models wait until these have seen half an hour of prices. One that closes a position waits while the market is closed or the account can't be reached, then fires if the first price after that is still past your limit. Each fires once, and again only after a minute back inside its limit, so when the closing bell cuts a sale short, Northbook tells you what is still held and leaves the rest to you. No position is opened on a price older than 30 seconds.
- **An alert that trades or watches the price belongs to one stock**, the one whose prices were on when you set it. It waits while other prices are on.
- **Every order is a limit order for the day**, written to `orders.jsonl` before it is sent. One that hasn't filled is cancelled after a minute, unless you sent it from TWS yourself. After a lost connection the app asks IBKR what happened and never sends anything twice. A stop that can't reach IBKR says so, and goes out again once it can.
- **When the connection drops**, as it does every night when TWS or IB Gateway restarts, the app says so and connects again by itself: after ten seconds, then at least once a minute until you choose something else. If IBKR stops serving prices after an outage, it asks for them again. After more than five minutes without prices the models start afresh.
- **Alerts only work while Northbook is open.** It asks before it closes on an alert that trades or an open order, and it keeps the computer awake while an alert watches the open market.
- **Daily ideas** can also be saved as a basket file and imported in TWS by hand, which works for any account.

Paper fills are IBKR's simulation. They don't show the queue, or what your own order does to the price.

[Other APIs that take orders](docs/trading-apis.md) from someone in Canada, with sources.

Settings are kept in `%LOCALAPPDATA%\Northbook`. If the app ever stops by itself, it says so at the next start, and what happened is in `crash.old.txt` there.

### Daily returns for the Ideas page

To recalculate the ideas with other costs, hedges or years, the app needs the daily returns of SPY and the 31 ideas. They aren't in this repository, because market prices may not be passed on. Make them from your own:

1. [Redo the research](#redo-the-research) with prices from IBKR or Tiingo.
2. Run these from the main folder. The first writes `data/returns.bin`, which git ignores, and the results that go into the app.

   ```powershell
   .venv\Scripts\python.exe -m northbook.terminal.export_app
   .venv\Scripts\python.exe tests\export_parity.py
   ```
3. Build the app again and run `install.ps1`, which copies `data/returns.bin` next to the settings.

## Web page and Python lab

Set up once, with Python 3.12 or later:

```powershell
python -m venv .venv
.venv\Scripts\python.exe -m pip install -e .[dev]
.venv\Scripts\python.exe -m northbook.lab.prices --source ibkr      # or tiingo; prices are not in the repository
```

Then:

```powershell
.venv\Scripts\python.exe -m northbook.terminal.server                              # simulated market, http://127.0.0.1:8460
.venv\Scripts\python.exe -m northbook.terminal.server --feed ibkr --symbol SPY     # live quotes from IB Gateway, paper port 4002
.venv\Scripts\python.exe -m pytest -n 8                                            # all tests, about 15 s
```

Add `?replay` to the address to see the recorded session instead of the live one.

### Connecting IBKR

1. Install IB Gateway 10.51 or later and sign in to the **paper** account yourself. Nothing here asks for or stores a password.
2. In Configure > Settings > API, turn on socket clients and use port 4002. Keep "Read-Only API" on unless you want the app to place paper orders.
3. Start the server with `--feed ibkr`. The panels need 32 minutes of quotes during US market hours before they fill in.

Tick-by-tick quotes need a US market-data subscription. A default account can stream about two symbols at once.

To try the connection without an account, start the stand-in gateway, then the server, in two terminals. Prices are simulated and the page says so.

```powershell
.venv\Scripts\python.exe -m northbook.ibkr.fakegateway --speed 20
.venv\Scripts\python.exe -m northbook.terminal.server --feed ibkr --clock 20
```

### Redo the research

```powershell
.venv\Scripts\python.exe -m northbook.lab.prices --source ibkr      # or tiingo, with a free key
.venv\Scripts\python.exe -m northbook.lab.campaign                  # daily ideas and calibration, about 4 min
.venv\Scripts\python.exe -m northbook.lab.book                      # order-book ideas, about 20 s
.venv\Scripts\python.exe audit\verify.py                            # independent recomputation, exits 1 on any mismatch
.venv\Scripts\python.exe -m northbook.terminal.build                # rebuild the page's data
.venv\Scripts\python.exe -m northbook.lab.signal --update           # what each daily idea wants at the next open
```

## Real data

Everything above runs on a simulated market or on daily prices. `northbook/real` tests the same claims on real quotes from two exchanges and at the best prices in the country, on the options of 32 stocks and funds, on prices from 1929 to 2005, on live crypto prices and on data scraped from the web. **[Results](runs/real/README.md)**

Each claim, its measure and its pass mark were committed in [plan.py](northbook/real/plan.py) before it was scored. The first plan passed a claim at one chance in twenty of luck, which is too easy for so many claims. The second one asks for less than one in a thousand, in every recording a claim is tested in, and that is the one the app and the results page go by.

```powershell
.venv\Scripts\python.exe -m northbook.collect.iex                  # every IEX quote and trade of the last five days, about 10 GB a day to read
.venv\Scripts\python.exe -m northbook.collect.tape                 # pack them for the desk, which can then replay them
.venv\Scripts\python.exe -m northbook.collect.nasdaq 20251208      # every order on Nasdaq for a sample day, 5 to 18 GB to read
.venv\Scripts\python.exe -m northbook.collect.nyse 20260701        # the best national prices and every US trade for a sample day, about 15 GB to read
.venv\Scripts\python.exe -m northbook.collect.options              # SPY option quotes for one day
.venv\Scripts\python.exe -m northbook.collect.orats                # quotes for the options of 32 stocks and funds
.venv\Scripts\python.exe -m northbook.collect.public               # Fed, Bank of Canada, CFTC and Wikipedia
.venv\Scripts\python.exe -m northbook.collect.kraken --hours 1     # live crypto order books
.venv\Scripts\python.exe -m northbook.real.ticks --explore         # the first plan: score the models; northbook/real/ticks.py says how to replay the days first
.venv\Scripts\python.exe -m northbook.real.options                 # what SPY options cost against what the app assumed
.venv\Scripts\python.exe -m northbook.real.stock_options           # the same for 31 other stocks and funds
.venv\Scripts\python.exe -m northbook.real.old                     # daily ideas on 1929 to 2005
.venv\Scripts\python.exe -m northbook.real.other                   # scraped signals
.venv\Scripts\python.exe -m northbook.real.live --hours 1          # paper trade crypto, then --score
.venv\Scripts\python.exe -m northbook.real.forward                 # write down what each daily idea wants before the open, then --score
.venv\Scripts\python.exe -m northbook.real.desk --replay           # the second plan: run the recorded days through the app's models, then without --replay to score them
.venv\Scripts\python.exe -m northbook.real.again                   # the second plan for daily ideas, options and crypto
.venv\Scripts\python.exe -m northbook.real.report                  # write the results page and what the app says about real data
```

| Source | What is free | May it be passed on? |
|---|---|---|
| [IEX](https://www.iex.io/legal/hist-data-terms) | Every quote and trade on its own exchange, the next morning (sometimes after the open), for five days | Yes, with its credit line |
| [Nasdaq's sample days](https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/) | Every order on its exchange, for more than twenty days since 2019 | I found no conditions, so I don't |
| [Nasdaq's options sample](https://emi.nasdaq.com/Options/) | The best quotes for most SPY options on one day in 2024 | I found no conditions, so I don't |
| [ORATS's samples](https://orats.com/university/historical-data) | Quotes for every US stock option near the close of one day in 2024, and for AAPL's every minute of one day in 2026 | I found no conditions, so I don't |
| [NYSE's sample days](https://ftp.nyse.com/Historical%20Data%20Samples/) | The best national prices and every US trade on two days in July 2026 | They are samples for review, so I don't |
| Federal Reserve, CFTC | Treasury yields, exchange rates, futures positions | Yes, public domain |
| Bank of Canada, Wikipedia page views | Exchange rates, daily readers | Yes, the bank asks for credit |
| [Ken French](https://mba.tuck.dartmouth.edu/pages/faculty/ken.french/data_library.html) | US market and industry returns since 1926 | No, statistics and charts only |
| Kraken | Live order books and trades | No, for your own use |
| IBKR, Tiingo | Daily prices, with an account or a free key | No |

[More free sources](docs/free-market-data.md), with what their terms allow.

The data that may be passed on is on the [research branch](https://github.com/nirry-dev/northbook/tree/research/market-data-2026-12-22/data/open). Data provided for free by IEX. By accessing or using IEX Historical Data, you agree to the [IEX Historical Data Terms of Use](https://www.iex.io/legal/hist-data-terms).

## Layout

| Folder | Contents |
|---|---|
| `northbook/models` | Monte Carlo ES, GARCH, hidden Markov, Hawkes, Bayes, Kalman, Kyle, order-flow imbalance, Avellaneda-Stoikov, Almgren-Chriss |
| `northbook/market` | Event-by-event order-book simulator |
| `northbook/ibkr` | Connection, request pacing, order guard, fees, stand-in gateway |
| `northbook/lab` | Prices, idea registry, backtester, pass rules, order-book study |
| `northbook/collect`, `northbook/real` | Free market data, and the tests on it |
| `northbook/terminal`, `site` | Live engine, server and page |
| `app` | Desktop app in Rust |
| `audit` | A second agent's code, written without seeing the lab's |
| `runs` | Results, idea registries, and a log of each time the held-back years were opened |

## IBKR Canada rules built in

- API orders for anything listed on a Canadian exchange are refused before they are sent, because IBKR Canada does not accept them.
- Orders go only to paper ports and paper (`DU`) accounts, as limit orders for whole shares, up to US$25,000. There is no short selling in cash, TFSA or RRSP accounts.
- The web page's connection is read-only and has no order code. The desktop app's price connection is too; its orders use a second one that refuses any account that isn't a paper account. The shadow market maker is a calculation.
- Requests are paced to IBKR's published history and tick limits.

## What to doubt

- **No real gateway has been used.** Both connections, Python and Rust, were tested only against the stand-in, which speaks IBKR's message format. The daily study used Yahoo Finance prices, and Yahoo's terms for Canada forbid automated downloads without its permission. Use IBKR or Tiingo to repeat it.
- **One pass rule changed after results were seen.** The first luck test (a deflated Sharpe ratio of 0.95) found only 8% of planted edges with a Sharpe of 1.6. Its replacement compares each idea with the best of 31 in simulated no-edge markets. That change let G50 reach the held-back years. See `AMENDMENTS` in `lab/registry.py`.
- **The overfit test was too easy.** Over all 31 ideas the probability of overfitting is 6%. Among the 14 with a positive Sharpe it is 35%, which would fail the 20% limit.
- **The market hedge flatters.** It is a trailing one-year beta, so it lags after crashes, and it is free. Use a hedge known at the open and charge for it before trusting any gated S&P idea.
- **Costs left out:** US dividend withholding, other taxes, currency moves, broker financing spread, and overnight financing for N1 and N3.
- **Assumed, not sourced:** a venue fee of $0.003 a share, no maker rebates, half-spreads of 1 to 4 basis points at the open, 1% a year to borrow.
- **The desk's market is simulated** unless you replay a recorded day or connect IBKR. On recorded days the market maker lost money at every source, before fees too. The forecast was larger than the cost of trading only 25 times, for 17 funds over 10 days. That is too seldom to tell whether trading it pays. Two sessions of paper trades on live crypto prices, 10,810 trades in nine hours, lost money before fees too.
- **What holds is small and rests on few days.** Waiting for a better moment saves 15 to 19 cents on 100 shares, measured on ten days and on funds whose spread is a cent or two. It leaves out what your own order does to the price, which no recording can show.
- **The forecast was changed after its first tests.** It leaves out trades reported far from the market because of what happened on two national days, so those days can't confirm it. It also uses the balance of the book alone whenever that has done better, a choice made on five other days. On two older days that nobody had opened, it explained 6.4% of the moves.
- IBKR stamps ticks to the second, so arrival time on this computer is used. Prints on one side within a millisecond count as one order. If ticks arrive in batches of 20 ms, the Hawkes decay reads about 10% too slow; at 100 ms, about 40%.

## The audit

`runs/audit.json` holds the audit after the fix. The first audit failed 58 of 316 checks, all from one closing trade the backtester had not charged for. `last_day_diagnosis` in that file describes that first run.

## License

MIT © Nirry

This covers the code, text and images. It doesn't cover market data. The files on the research branch keep their sources' terms, which are listed beside them. The daily idea results in `runs`, `site/lab.json` and `app/assets/lab.json` were calculated from Yahoo Finance prices. Commits before 22 December 2026 also hold a file of daily returns worked out from them, `app/assets/returns.bin`. Check Yahoo's terms before you reuse any of it.
