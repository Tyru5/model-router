"""In-memory stores used by the API and tests."""

from payments.cache import TTLCache

IDEMPOTENCY = TTLCache()
charges = {}
