# APIs that take orders

What someone in Canada can send orders to from a program, checked on 22 December 2026 on each provider's own pages. Rules and fees change, so confirm them before you rely on them. Northbook connects to IBKR only, and only to paper accounts.

| Provider | Orders from a program | Trying it without money |
|---|---|---|
| [IBKR Canada](https://www.interactivebrokers.com/docs/tws-api/doc/notes-limitations/tws-api-limitations) | US shares, funds and options, and other listings abroad. Nothing listed on a Canadian exchange | Paper account. [Its fills are simulated](https://www.interactivebrokers.com/docs/tws-api/order-types/limitations) |
| [moomoo Canada](https://openapi.moomoo.com/moomoo-api-doc/en/intro/intro.html) | US shares, funds and options | [Paper accounts in the same API](https://openapi.moomoo.com/moomoo-api-doc/en/qa/trade.html). That Canadian clients get them is not confirmed |
| [OANDA](https://developer.oanda.com/rest-live-v20/introduction/) | Currencies | Demo account |
| [Kraken](https://support.kraken.com/articles/where-is-kraken-licensed-or-regulated) | Crypto, bought and sold outright. No margin or derivatives in Canada. [Fees](https://support.kraken.com/articles/201893638-how-trading-fees-work-on-kraken) are far wider than its spreads | No. An order can be [checked without being placed](https://docs.kraken.com/api-reference/trading/add-order) |
| [Questrade](https://www.questrade.com/api/documentation/getting-started) | None from your own programs, which can only read. Partner companies can place trades. Its [connection for AI assistants](https://www.questrade.com/learning/using-questrade/connect-your-questrade-account-to-ai) can draft an order that you approve | [Practice account](https://www.questrade.com/api/free-practice-account) |
| [Webull Canada](https://technode.global/prnasia/webull-canada-introduces-ai-powered-investing-that-lets-you-trade-using-plain-language/) | Through an AI assistant, much like Questrade. Whether Canadians can use [its API](https://developer.webull.com/apis/docs/authentication/IndividualApplicationAPI/) is not confirmed | [Paper trading in its app](https://etfmarket.cboe.com/canada/en/news/webull-launches-in-canada) |
| [Alpaca](https://docs.alpaca.markets/us/docs/paper-trading) | US shares and options. Whether Canadians can open a live account is not confirmed | Paper account, open to anyone |

## At IBKR

- **An order can wait for you.** Sent with [`Transmit` off](https://www.interactivebrokers.com/docs/tws-api/doc/orders/place-order), it appears in TWS and goes nowhere until you press Transmit. TWS forgets it when it restarts.
- **A file works too.** TWS imports a [basket file](https://www.ibkrguides.com/traderworkstation/basket-fields.htm), so orders can be prepared for an account that Northbook never connects to.
- **Live prices may cost extra.** Alerts on live prices need every quote as it happens, which takes a US market-data subscription. IBKR's [free live quotes](https://www.interactivebrokers.com/en/pricing/market-data-pricing.php) come from Cboe One and IEX only, and that page doesn't say whether programs get them. The daily ideas don't need live prices.
- **What US options cost:** [US$0.65 a contract](https://www.interactivebrokers.ca/en/pricing/commissions-options.php?region=americas), less when the option costs US$0.10 or less, at least US$1 an order, plus exchange and regulatory fees.
- **Registered accounts:** IBKR's lists for [TFSA and RRSP accounts](https://www.interactivebrokers.ca/en/accounts/rsp_tfsa_information.php) allow buying calls and puts, covered calls and protective puts. Some of those pages are old, so ask IBKR first.
