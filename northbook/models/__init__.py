"""The ten models from the brief. Each module states its equation, and each
has a test in tests/test_models.py that checks it against an answer known in
advance (a closed form, a brute-force computation, or a planted truth)."""
from . import montecarlo, garch, hmm, hawkes, bayes, kalman, kyle, ofi, avellaneda, almgren  # noqa: F401
