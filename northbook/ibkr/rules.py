"""What an Interactive Brokers Canada account may do through the API, and what it costs.

Orders are refused unless every check passes, so an unknown exchange, an unqualified
contract or a live account is a refusal rather than a warning.

Sources, read 2026-12-21:
  API limits  https://www.interactivebrokers.com/docs/tws-api/doc/notes-limitations/tws-api-limitations
  Stocks      https://www.interactivebrokers.ca/en/pricing/commissions-stocks.php
  Currency    https://www.interactivebrokers.ca/en/pricing/commissions-spot-currencies.php
"""
from dataclasses import dataclass
import numpy as np

# IBKR's codes for exchanges where a US stock or ETF can have its primary listing.
US_LISTING = frozenset({"NYSE", "NASDAQ", "ISLAND", "ARCA", "AMEX", "BATS"})
# Canadian venues, only used to explain a refusal. The allow-list above is what decides.
CANADIAN = frozenset({"TSE", "VENTURE", "AEQLIT", "AEQNEO", "NEOE", "NEOD", "ALPHA", "ALPHA2", "PURE", "CSE2", "OMEGA",
                      "OMEGA2", "LYNX", "CHIX_CA", "CHIXCA", "CXC", "CX2", "TRIACT", "MATCHNOW", "CDE", "ICECA"})
PAPER_PORTS = frozenset({4002, 7497})
NO_SHORTING = frozenset({"cash", "tfsa", "rrsp"})


class OrderRefused(Exception):
    """The order never left this process."""


def is_canadian(contract):
    codes = {contract.primaryExchange, *contract.exchange.split(",")}
    return contract.currency == "CAD" or bool(codes & CANADIAN)


@dataclass(frozen=True)
class Guard:
    port: int
    account: str
    profile: str = "margin"          # margin, cash, tfsa, rrsp
    max_notional: float = 25_000.0   # US dollars per order

    def check(self, contract, side, qty, limit, position=0.0):
        """Return None if the order may be sent, else raise OrderRefused with the reason."""
        def no(why):
            raise OrderRefused(why)
        if self.port not in PAPER_PORTS:
            no(f"port {self.port} is not a paper-trading port")
        if not self.account.startswith("DU"):
            no("not a paper account (IBKR paper accounts start with DU)")
        if not contract.conId:
            no("contract has not been confirmed with IBKR, so its listing exchange is unknown")
        if is_canadian(contract):
            no(f"{contract.symbol} is listed in Canada ({contract.primaryExchange or contract.exchange}). IBKR Canada "
               "does not accept API orders for Canadian-exchange products; enter it by hand in TWS")
        if contract.secType != "STK" or contract.currency != "USD":
            no(f"only US-dollar stocks and ETFs are supported, not {contract.secType} in {contract.currency}")
        if contract.primaryExchange not in US_LISTING:
            no(f"listing exchange {contract.primaryExchange or 'unknown'} is not on the US allow-list")
        if contract.exchange not in US_LISTING | {"SMART"}:
            no(f"routing to {contract.exchange} is not allowed")
        if side not in ("BUY", "SELL"):
            no(f"unknown side {side}")
        if not (qty > 0 and qty == int(qty)):
            no("quantity must be a whole number of shares")
        if not (limit and np.isfinite(limit) and limit > 0):
            no("only limit orders are supported")
        # Getting out of a position has no cap.
        out = position >= qty if side == "SELL" else -position >= qty
        if qty * limit > self.max_notional and not out:
            no(f"US${qty * limit:,.0f} is over the US${self.max_notional:,.0f} per-order cap")
        if self.profile in NO_SHORTING and side == "SELL" and qty > position:
            no(f"a {self.profile} account cannot sell short")


@dataclass(frozen=True)
class Fees:
    """US stock costs for a Canadian client, in US dollars.

    `remove` is what venues charge to take liquidity. IBKR passes it through on
    tiered pricing and it varies by venue; 0.0030 a share is assumed here. No
    rebate is assumed for adding liquidity.
    """
    plan: str = "tiered"
    remove: float = 0.0030

    def order(self, shares, price, sell, taker=True):
        """Commission plus every per-order fee. Works on scalars or arrays."""
        n, px, sell = np.abs(np.asarray(shares, float)), np.asarray(price, float), np.asarray(sell, bool)
        value = n * px
        if self.plan == "tiered":
            c = np.minimum(np.maximum(0.35, 0.0035 * n), 0.01 * value)
            c = c * (1 + 0.000175 + 0.00056) + 0.0002 * n + (self.remove * n if taker else 0.0)
        elif self.plan == "fixed":
            c = np.minimum(np.maximum(1.00, 0.005 * n), 0.01 * value)
        else:
            raise ValueError(self.plan)
        c = c + 0.000003 * n + np.where(sell, 0.0000206 * value + 0.000195 * n, 0.0)
        return np.where(n > 0, c, 0.0)


def convert_currency(usd, how="idealpro"):
    """Cost of one CAD/USD conversion: a spot trade (0.2 bp, US$2 minimum) or automatic (3 bp)."""
    v = abs(float(usd))
    return 0.0 if v == 0 else max(2.0, 0.00002 * v) if how == "idealpro" else 0.0003 * v
