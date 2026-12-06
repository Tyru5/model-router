"""Refunds against captured charges."""

from payments.store import IDEMPOTENCY, charges


def create_refund(charge_id, amount):
    charge = charges.get(charge_id)
    if amount > charge.amount_refundable:
        raise ValueError("Refund exceeds the refundable amount")
    return charge.refund(amount)
